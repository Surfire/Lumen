import AppKit
import ApplicationServices
import Darwin
import Foundation

// MARK: - Redacted Diagnostics Payload (lumen-domain::diagnostics)

struct DiagnosticEventPayload: Codable, Equatable, Sendable {
    let ts_unix: UInt64
    let level: String
    let component: String
    let message: String
}

struct DiagnosticRowPayload: Codable, Equatable, Sendable {
    let label: String
    let value: String
}

struct DiagnosticSectionPayload: Codable, Equatable, Sendable {
    let title: String
    let rows: [DiagnosticRowPayload]
}

struct DiagnosticsReportPayload: Codable, Equatable, Sendable {
    let generated_at: String
    let app_version: String
    let app_build: String
    let platform: String
    let arch: String
    let rosetta_translated: Bool?
    let os_version: String
    let cpu_model: String
    let cpu_cores: UInt32?
    let cpu_features: [String]
    let ram_mb: UInt64?
    let memory_tier: String
    let gpu_summary: String?
    let install_mode: String?
    let home_hint: String?
    let sections: [DiagnosticSectionPayload]
    let gemma_stderr_tail: String?
    let panic_log_tail: String?
    let events: [DiagnosticEventPayload]
}

private struct DiagnosticsFormatResult: Decodable {
    let report: String
    let bytes: Int
}

private struct DiagnosticsFFIReply: Decodable {
    let result: DiagnosticsFormatResult?
    let error: String?
}

/// Process-local in-memory ring buffer and on-demand redacted diagnostics report builder.
///
/// Zero disk I/O during normal operation and zero per-keystroke hot-path overhead:
/// call `record(...)` only on low-frequency lifecycle transitions or error paths, and
/// invoke `buildReport(...)` only when the user explicitly clicks "Export Diagnostics…".
final class LauncherDiagnostics: @unchecked Sendable {
    static let shared = LauncherDiagnostics()
    static let maxEvents = 200
    static let maxMessageBytes = 512
    static let maxTotalBytes = 64 * 1024

    private let lock = NSLock()
    private var events: [DiagnosticEventPayload] = []
    private var totalMessageBytes = 0

    func record(level: String = "INFO", component: String, message: String) {
        let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let clamped = Self.clampUTF8(trimmed, maxBytes: Self.maxMessageBytes)
        let entry = DiagnosticEventPayload(
            ts_unix: UInt64(max(0, Int64(Date().timeIntervalSince1970))),
            level: level.uppercased(),
            component: component,
            message: clamped
        )
        lock.lock()
        defer { lock.unlock() }
        while events.count >= Self.maxEvents
            || (!events.isEmpty && totalMessageBytes + clamped.utf8.count > Self.maxTotalBytes)
        {
            let evicted = events.removeFirst()
            totalMessageBytes = max(0, totalMessageBytes - evicted.message.utf8.count)
        }
        events.append(entry)
        totalMessageBytes += clamped.utf8.count
    }

    func snapshotEvents() -> [DiagnosticEventPayload] {
        lock.lock()
        defer { lock.unlock() }
        return events
    }

    func resetForTesting() {
        lock.lock()
        defer { lock.unlock() }
        events.removeAll()
        totalMessageBytes = 0
    }

    // MARK: - OS-Anchored Hardware & Runtime Probes (Export-Time Only)

    static var runningArch: String {
        #if arch(x86_64)
        return "x86_64"
        #else
        return "arm64"
        #endif
    }

    static var isRosettaTranslated: Bool {
        sysctlInt32("sysctl.proc_translated") == 1
    }

    static var cpuModel: String {
        sysctlString("machdep.cpu.brand_string")
            ?? sysctlString("hw.model")
            ?? "unknown"
    }

    static var cpuFeatures: [String] {
        var features: [String] = []
        #if arch(x86_64)
        let probes: [(String, String)] = [
            ("hw.optional.avx1_0", "AVX"),
            ("hw.optional.avx2_0", "AVX2"),
            ("hw.optional.f16c", "F16C"),
            ("hw.optional.fma", "FMA"),
            ("hw.optional.sse4_2", "SSE4.2"),
        ]
        #else
        let probes: [(String, String)] = [
            ("hw.optional.neon", "NEON"),
            ("hw.optional.arm.FEAT_DotProd", "DotProd"),
            ("hw.optional.arm.FEAT_FP16", "FP16"),
        ]
        #endif
        for (key, label) in probes where sysctlInt32(key) == 1 {
            features.append(label)
        }
        return features
    }

    static var memorySummary: (ramMB: UInt64, tier: String) {
        let bytes = ProcessInfo.processInfo.physicalMemory
        let mb = bytes / (1024 * 1024)
        let tier: String
        if bytes <= 10 * 1024 * 1024 * 1024 {
            tier = "Low (<=10 GiB)"
        } else if bytes <= 24 * 1024 * 1024 * 1024 {
            tier = "Balanced (<=24 GiB)"
        } else {
            tier = "High (>24 GiB)"
        }
        return (mb, tier)
    }

    static func defaultFileName(date: Date = Date()) -> String {
        let fmt = DateFormatter()
        fmt.locale = Locale(identifier: "en_US_POSIX")
        fmt.timeZone = TimeZone(secondsFromGMT: 0)
        fmt.dateFormat = "yyyyMMdd-HHmmss"
        return "Lumen-diagnostics-\(fmt.string(from: date)).txt"
    }

    static func isoTimestamp(_ date: Date = Date()) -> String {
        let fmt = ISO8601DateFormatter()
        fmt.formatOptions = [.withInternetDateTime]
        return fmt.string(from: date)
    }

    // MARK: - Redacted Report Formatting via Shared Rust Domain FFI

    static func formatViaFFI(_ payload: DiagnosticsReportPayload) -> String {
        let encoder = JSONEncoder()
        guard let reqData = try? encoder.encode(payload),
              let reqText = String(data: reqData, encoding: .utf8) else {
            return "# Lumen Diagnostics Report\nFailed to encode diagnostics snapshot.\n"
        }
        return reqText.withCString { cstr in
            guard let ptr = lumen_domain_format_diagnostics_json(cstr) else {
                return "# Lumen Diagnostics Report\nDiagnostics formatter returned null.\n"
            }
            defer { lumen_string_free(ptr) }
            let raw = String(cString: ptr)
            if let data = raw.data(using: .utf8),
               let decoded = try? JSONDecoder().decode(DiagnosticsFFIReply.self, from: data),
               let report = decoded.result?.report {
                return report
            }
            return "# Lumen Diagnostics Report\nDiagnostics formatter error.\n"
        }
    }

    @MainActor
    static func buildReport(
        model: Launcher,
        indexStatus: IndexStatusState,
        updates: UpdateSettings?,
        volumes: ExternalVolumeCatalog,
        gemmaAssets: GemmaAssetManager? = nil,
        diagnostics: LauncherDiagnostics = .shared
    ) -> String {
        let gemmaAssets = gemmaAssets ?? .shared
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "dev"
        let build = info?["CFBundleVersion"] as? String ?? "0"
        let mem = memorySummary
        let axTrusted = AXIsProcessTrusted()

        let signingMode: String
        if let updates {
            signingMode = updates.isAdHocBuild ? "community ad-hoc" : "signed"
        } else {
            signingMode = "unknown"
        }

        // 1. Index & Watcher counts only (never file paths or names).
        var indexRows: [DiagnosticRowPayload] = [
            .init(label: "Index Phase", value: String(describing: indexStatus.indexPhase)),
            .init(label: "Watch State", value: String(describing: indexStatus.watchState)),
            .init(label: "Documents Enabled", value: indexStatus.scope.documents ? "yes" : "no"),
            .init(label: "Content Folders", value: "\(indexStatus.scope.contentFolders.count) configured"),
            .init(label: "Image Indexing Enabled", value: (indexStatus.scope.content_filter?.enable_images ?? false) ? "yes" : "no"),
            .init(label: "Content Paused", value: indexStatus.contentPaused ? "yes" : "no"),
            .init(label: "Embedding Paused", value: indexStatus.embeddingPaused ? "yes" : "no"),
            .init(label: "Power Deferred", value: indexStatus.powerDeferred ? "yes" : "no"),
            .init(label: "External Volumes", value: "\(volumes.volumes.count) tracked"),
        ]
        if let report = indexStatus.indexReport {
            indexRows.append(.init(label: "Indexed Items", value: "\(report.items)"))
            if let docs = report.documents {
                indexRows.append(.init(label: "Indexed Documents", value: "\(docs)"))
            }
            if let unread = report.documents_not_read {
                indexRows.append(.init(label: "Documents Not Read", value: "\(unread)"))
            }
            if let placeholders = report.placeholders {
                indexRows.append(.init(label: "Cloud Placeholders", value: "\(placeholders)"))
            }
            if let unreadable = report.entries_unreadable {
                indexRows.append(.init(label: "Entries Unreadable", value: "\(unreadable)"))
            }
        }
        if let content = indexStatus.contentCoverage {
            indexRows.append(.init(label: "Content Queue", value: "checked=\(content.checked)/\(content.total), pending=\(content.pending)"))
        }
        if let notice = indexStatus.indexNotice {
            indexRows.append(.init(label: "Last Index Notice", value: "\(notice.problem): \(notice.detail)"))
        }
        if let notice = indexStatus.watchNotice {
            indexRows.append(.init(label: "Last Watch Notice", value: "\(notice.problem): \(notice.detail)"))
        }

        // 2. Permissions & Hotkey.
        let hotKeyText = model.hotKey?.label ?? "disabled"
        let hotKeyIssueText = model.hotKeyIssue.map { String(describing: $0) } ?? "none"
        let permRows: [DiagnosticRowPayload] = [
            .init(label: "Accessibility (AX)", value: axTrusted ? "granted" : "not granted"),
            .init(label: "Global HotKey", value: hotKeyText),
            .init(label: "Global HotKey Issue", value: hotKeyIssueText),
            .init(label: "Interface Language", value: model.zh ? "zh-Hans" : "en"),
        ]

        // 3. Offline Gemma & Semantic backend.
        let expectedBackend = runningArch == "x86_64" ? "CPU + Accelerate BLAS (gpu_layers=0)" : "Metal (gpu_layers=99)"
        var gemmaRows: [DiagnosticRowPayload] = [
            .init(label: "Text Embedding Mode", value: String(describing: model.textEmbeddingBackend.mode)),
            .init(label: "Expected Gemma Backend", value: expectedBackend),
            .init(label: "Text Assets Installed", value: gemmaAssets.textInstalled ? "yes" : "no"),
            .init(label: "Image Projector Installed", value: gemmaAssets.imageInstalled ? "yes" : "no"),
            .init(label: "Local Model State", value: String(describing: indexStatus.localModelState)),
            .init(label: "Embedding State", value: String(describing: indexStatus.embeddingState)),
        ]
        if let manifest = gemmaAssets.manifest {
            gemmaRows.append(.init(label: "Pinned Runtime Archive", value: manifest.archiveName))
        }
        if let cov = indexStatus.gemmaCoverage {
            gemmaRows.append(.init(
                label: "Gemma Coverage",
                value: "embedded=\(cov.embedded_chunks), skipped=\(cov.skipped_chunks), pending=\(cov.pending), limited=\(cov.limited)"
            ))
        }
        if let notice = indexStatus.embeddingNotice {
            gemmaRows.append(.init(label: "Last Embedding Notice", value: "\(notice.problem): \(notice.detail)"))
        }

        // 4. Updater status.
        var updaterRows: [DiagnosticRowPayload] = []
        if let updates {
            updaterRows = [
                .init(label: "Channel", value: updates.updateChannel.rawValue),
                .init(label: "Auto Check", value: updates.autoCheckUpdates ? "yes" : "no"),
                .init(label: "In-Place Eligible", value: updates.canInstallInPlace ? "yes" : "no"),
                .init(label: "Last Error", value: updates.error ?? "none"),
            ]
        }

        var sections: [DiagnosticSectionPayload] = [
            .init(title: "Index & Watcher", rows: indexRows),
            .init(title: "Permissions & HotKey", rows: permRows),
            .init(title: "Offline Gemma & Embeddings", rows: gemmaRows),
        ]
        if !updaterRows.isEmpty {
            sections.append(.init(title: "Updater", rows: updaterRows))
        }

        let payload = DiagnosticsReportPayload(
            generated_at: isoTimestamp(),
            app_version: version,
            app_build: build,
            platform: "macos",
            arch: runningArch,
            rosetta_translated: isRosettaTranslated,
            os_version: ProcessInfo.processInfo.operatingSystemVersionString,
            cpu_model: cpuModel,
            cpu_cores: UInt32(max(0, ProcessInfo.processInfo.processorCount)),
            cpu_features: cpuFeatures,
            ram_mb: mem.ramMB,
            memory_tier: mem.tier,
            gpu_summary: nil,
            install_mode: signingMode,
            home_hint: FileManager.default.homeDirectoryForCurrentUser.path,
            sections: sections,
            gemma_stderr_tail: nil,
            panic_log_tail: nil,
            events: diagnostics.snapshotEvents()
        )
        return formatViaFFI(payload)
    }

    static func exportReport(_ report: String, to url: URL) throws {
        try Data(report.utf8).write(to: url, options: .atomic)
    }

    // MARK: - Helpers

    private static func clampUTF8(_ text: String, maxBytes: Int) -> String {
        let utf8 = text.utf8
        if utf8.count <= maxBytes { return text }
        let target = max(0, maxBytes - 3)
        var end = text.startIndex
        var count = 0
        for idx in text.indices {
            let charLen = text[idx].utf8.count
            if count + charLen > target { break }
            count += charLen
            end = text.index(after: idx)
        }
        return String(text[..<end]) + "..."
    }

    private static func sysctlInt32(_ name: String) -> Int32? {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
        return value
    }

    private static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buf = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buf, &size, nil, 0) == 0 else { return nil }
        let trimmed = String(cString: buf).trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
