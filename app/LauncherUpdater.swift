import AppKit
import Combine
import CryptoKit
import Darwin
import Foundation
import Security

struct LumenSemVer: Equatable, Comparable {
    enum PreIdentifier: Equatable, Comparable {
        case numeric(UInt64)
        case alphanumeric(String)

        static func < (lhs: PreIdentifier, rhs: PreIdentifier) -> Bool {
            switch (lhs, rhs) {
            case let (.numeric(a), .numeric(b)):
                return a < b
            case (.numeric, .alphanumeric):
                return true
            case (.alphanumeric, .numeric):
                return false
            case let (.alphanumeric(a), .alphanumeric(b)):
                return a.utf8.lexicographicallyPrecedes(b.utf8)
            }
        }
    }

    let major: UInt64
    let minor: UInt64
    let patch: UInt64
    let pre: [PreIdentifier]

    static func parse(_ raw: String) -> LumenSemVer? {
        guard !raw.isEmpty else { return nil }
        let withoutBuild: Substring
        if let plus = raw.firstIndex(of: "+") {
            let buildRaw = raw[raw.index(after: plus)...]
            guard isValidIdentifierSequence(buildRaw) else { return nil }
            withoutBuild = raw[..<plus]
        } else {
            withoutBuild = raw[...]
        }

        let coreRaw: Substring
        let preRaw: Substring?
        if let dash = withoutBuild.firstIndex(of: "-") {
            coreRaw = withoutBuild[..<dash]
            preRaw = withoutBuild[withoutBuild.index(after: dash)...]
        } else {
            coreRaw = withoutBuild
            preRaw = nil
        }

        let coreParts = coreRaw.split(separator: ".", omittingEmptySubsequences: false)
        guard coreParts.count == 3,
              let major = parseNumericComponent(coreParts[0]),
              let minor = parseNumericComponent(coreParts[1]),
              let patch = parseNumericComponent(coreParts[2]) else {
            return nil
        }

        var parsedPre: [PreIdentifier] = []
        if let preRaw {
            guard !preRaw.isEmpty else { return nil }
            for segment in preRaw.split(separator: ".", omittingEmptySubsequences: false) {
                guard isValidIdentifierSegment(segment) else { return nil }
                if segment.utf8.allSatisfy(isAsciiDigit) {
                    guard let value = parseNumericComponent(segment) else { return nil }
                    parsedPre.append(.numeric(value))
                } else {
                    parsedPre.append(.alphanumeric(String(segment)))
                }
            }
        }

        return LumenSemVer(major: major, minor: minor, patch: patch, pre: parsedPre)
    }

    static func < (lhs: LumenSemVer, rhs: LumenSemVer) -> Bool {
        if (lhs.major, lhs.minor, lhs.patch) != (rhs.major, rhs.minor, rhs.patch) {
            return (lhs.major, lhs.minor, lhs.patch) < (rhs.major, rhs.minor, rhs.patch)
        }
        if lhs.pre.isEmpty != rhs.pre.isEmpty {
            return !lhs.pre.isEmpty
        }
        for (a, b) in zip(lhs.pre, rhs.pre) where a != b {
            return a < b
        }
        return lhs.pre.count < rhs.pre.count
    }

    private static func isAsciiDigit(_ byte: UInt8) -> Bool {
        byte >= 0x30 && byte <= 0x39
    }

    private static func isValidIdentifierChar(_ byte: UInt8) -> Bool {
        isAsciiDigit(byte)
            || (byte >= 0x41 && byte <= 0x5A)
            || (byte >= 0x61 && byte <= 0x7A)
            || byte == 0x2D
    }

    private static func isValidIdentifierSegment(_ segment: Substring) -> Bool {
        !segment.isEmpty && segment.utf8.allSatisfy(isValidIdentifierChar)
    }

    private static func isValidIdentifierSequence(_ raw: Substring) -> Bool {
        guard !raw.isEmpty else { return false }
        return raw.split(separator: ".", omittingEmptySubsequences: false).allSatisfy(isValidIdentifierSegment)
    }

    private static func parseNumericComponent(_ raw: Substring) -> UInt64? {
        guard !raw.isEmpty, raw.utf8.allSatisfy(isAsciiDigit) else { return nil }
        guard raw == "0" || !raw.hasPrefix("0") else { return nil }
        return UInt64(raw)
    }
}

struct LumenRelease: Decodable, Equatable {
    let version: String
    let build: String
    let url: URL
    let sha256: String
    let notes: String
}

enum UpdateChannel: String, CaseIterable, Codable, Sendable {
    case stable
    case prerelease
}

struct UpdateCheckResult: Equatable {
    let release: LumenRelease?
    let installableInPlace: Bool
}

private struct UpdateError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

private enum DownloadError: LocalizedError {
    case notFound
    case message(String)

    var errorDescription: String? {
        switch self {
        case .notFound:
            "The update server did not return a download."
        case let .message(message):
            message
        }
    }
}

final class LauncherUpdater: Sendable {
    private static let feed = URL(string: "https://github.com/Surfire/Lumen/releases/latest/download/lumen-update.json.cms")!
    private static let adHocFeed = URL(string: "https://github.com/Surfire/Lumen/releases/latest/download/lumen-update.json")!
    private static let releasesAPI = URL(string: "https://api.github.com/repos/Surfire/Lumen/releases?per_page=10")!
    private static let manifestByteLimit = 256 * 1024
    private static let releasesByteLimit = 1024 * 1024
    private static let bundleIdentifier = "io.github.surfire.lumen"
    static let localSignerCommonName = "Lumen Local Code Signing"
    static let localSignerCommonNames: Set<String> = [
        "Lumen Local Code Signing",
        "Lumen Local Signer",
    ]
    private static let validation = SecCSFlags(rawValue: kSecCSCheckAllArchitectures | kSecCSCheckNestedCode | kSecCSStrictValidate)

    private enum SigningMode {
        case releaseSigned(SecRequirement, SecCertificate)
        case localSigner(SecRequirement, SecCertificate, String)
        case adHoc
    }

    private struct GitHubReleaseEntry: Decodable {
        struct Asset: Decodable {
            let name: String
            let browser_download_url: String
        }

        let draft: Bool?
        let prerelease: Bool?
        let tag_name: String
        let assets: [Asset]
    }
    private let feed: URL
    private let session: URLSession
    private let transport: UpdateTransport
    private let bundle: URL

    var bundleURL: URL { bundle }

    private init(feed: URL, loopbackOnly: Bool) {
        self.feed = feed
        transport = UpdateTransport(loopbackOnly: loopbackOnly)
        let config = URLSessionConfiguration.default
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.timeoutIntervalForResource = 300
        session = URLSession(configuration: config, delegate: transport, delegateQueue: nil)
        bundle = Bundle.main.bundleURL
    }

    #if LUMEN_SMOKE
    convenience init(smokeFeed: URL? = nil) {
        self.init(feed: smokeFeed ?? Self.feed, loopbackOnly: smokeFeed != nil)
    }
    #else
    convenience init() {
        self.init(feed: Self.feed, loopbackOnly: false)
    }
    #endif

    deinit { session.finishTasksAndInvalidate() }

    func isReleaseSigned() -> Bool {
        if case .releaseSigned = runningSigningMode() {
            return true
        }
        return false
    }

    func isLocalSignerSigned() -> Bool {
        if case .localSigner = runningSigningMode() {
            return true
        }
        return false
    }

    private func isPinnedCommunityReleaseURL(_ url: URL) -> Bool {
        guard transport.allows(url) else { return false }
        if transport.loopbackOnly {
            return true
        }
        return url.scheme?.lowercased() == "https"
            && url.host?.lowercased() == "github.com"
            && url.path.hasPrefix("/Surfire/Lumen/releases/")
    }

    func check(from url: URL? = nil, channel: UpdateChannel = .stable) async throws -> LumenRelease? {
        let (_, certificate) = try runningIdentity()
        let cms = try await downloadBytes(url ?? feed, limit: Self.manifestByteLimit, message: "Invalid release manifest size.")
        return try Self.parseAndCompareManifest(Self.signedContent(cms, certificate), transport: transport, channel: channel)
    }

    func checkAdHoc(from url: URL? = nil, channel: UpdateChannel = .stable) async throws -> LumenRelease? {
        let payload = try await downloadBytes(url ?? Self.adHocFeed, limit: Self.manifestByteLimit, message: "Invalid release manifest size.")
        return try Self.parseAndCompareManifest(payload, transport: transport, channel: channel)
    }

    private var adHocFallbackFeed: URL? {
        if feed == Self.feed {
            return Self.adHocFeed
        }
        if feed.pathExtension == "cms" {
            return feed.deletingPathExtension()
        }
        return nil
    }

    func checkForUpdates(channel: UpdateChannel = .stable) async throws -> UpdateCheckResult {
        if channel == .prerelease, feed == Self.feed {
            return try await checkForPrereleaseUpdates()
        }
        switch runningSigningMode() {
        case .releaseSigned:
            do {
                let found = try await check(channel: channel)
                return UpdateCheckResult(release: found, installableInPlace: true)
            } catch DownloadError.notFound {
                guard let fallback = adHocFallbackFeed else {
                    throw DownloadError.notFound
                }
                return UpdateCheckResult(release: try await checkAdHoc(from: fallback, channel: channel), installableInPlace: false)
            }
        case .localSigner, .adHoc:
            let manifestURL = adHocFallbackFeed ?? (feed.pathExtension == "json" ? feed : Self.adHocFeed)
            let found = try await checkAdHoc(from: manifestURL, channel: channel)
            let canInstall = isPinnedCommunityReleaseURL(manifestURL)
                && (found.map { isPinnedCommunityReleaseURL($0.url) } ?? true)
            return UpdateCheckResult(release: found, installableInPlace: canInstall)
        }
    }

    private func checkForPrereleaseUpdates() async throws -> UpdateCheckResult {
        let mode = runningSigningMode()
        let isRelease: Bool
        if case .releaseSigned = mode {
            isRelease = true
        } else {
            isRelease = false
        }
        let shortVersion = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String)
            .flatMap { $0.isEmpty ? nil : $0 } ?? "0.0.0"
        let headers = [
            "User-Agent": "Lumen/\(shortVersion)",
            "Accept": "application/vnd.github+json",
        ]
        let releasesData = try await downloadBytes(
            Self.releasesAPI,
            limit: Self.releasesByteLimit,
            message: "Invalid release feed size.",
            headers: headers
        )
        guard let manifestURL = Self.selectReleaseManifestURL(
            fromReleasesJSON: releasesData,
            channel: .prerelease,
            preferSignedCMS: isRelease,
            transport: transport
        ) else {
            return UpdateCheckResult(release: nil, installableInPlace: true)
        }
        let isSignedCMS = manifestURL.lastPathComponent == "lumen-update.json.cms"
        if isSignedCMS && isRelease {
            let found = try await check(from: manifestURL, channel: .prerelease)
            return UpdateCheckResult(release: found, installableInPlace: true)
        }
        let found = try await checkAdHoc(from: manifestURL, channel: .prerelease)
        if isRelease {
            return UpdateCheckResult(release: found, installableInPlace: false)
        }
        let canInstall = isPinnedCommunityReleaseURL(manifestURL)
            && (found.map { isPinnedCommunityReleaseURL($0.url) } ?? true)
        return UpdateCheckResult(release: found, installableInPlace: canInstall)
    }

    static func selectReleaseManifestURL(
        fromReleasesJSON data: Data,
        channel: UpdateChannel,
        preferSignedCMS: Bool,
        transport: UpdateTransport
    ) -> URL? {
        guard let entries = try? JSONDecoder().decode([GitHubReleaseEntry].self, from: data) else {
            return nil
        }
        var best: (version: LumenSemVer, url: URL)?
        for entry in entries {
            if entry.draft == true { continue }
            if channel == .stable && entry.prerelease == true { continue }
            let rawTag = entry.tag_name
            let versionString = (rawTag.hasPrefix("v") || rawTag.hasPrefix("V"))
                ? String(rawTag.dropFirst())
                : rawTag
            guard let semVer = LumenSemVer.parse(versionString) else { continue }
            guard let assetURL = selectManifestAssetURL(
                from: entry.assets,
                preferSignedCMS: preferSignedCMS,
                transport: transport
            ) else { continue }
            if let currentBest = best {
                if semVer > currentBest.version {
                    best = (semVer, assetURL)
                }
            } else {
                best = (semVer, assetURL)
            }
        }
        return best?.url
    }

    private static func selectManifestAssetURL(
        from assets: [GitHubReleaseEntry.Asset],
        preferSignedCMS: Bool,
        transport: UpdateTransport
    ) -> URL? {
        let preferredNames = preferSignedCMS
            ? ["lumen-update.json.cms", "lumen-update.json"]
            : ["lumen-update.json"]
        for targetName in preferredNames {
            for asset in assets where asset.name == targetName {
                if let url = URL(string: asset.browser_download_url), transport.allows(url) {
                    return url
                }
            }
        }
        return nil
    }

    nonisolated static func releasePageURL(for release: LumenRelease?) -> URL {
        if let release {
            return URL(string: "https://github.com/Surfire/Lumen/releases/tag/v\(release.version)")
                ?? URL(string: "https://github.com/Surfire/Lumen/releases/latest")!
        }
        return URL(string: "https://github.com/Surfire/Lumen/releases/latest")!
    }

    @MainActor
    static func relaunchBundle(at bundleURL: URL) {
        let targetPath: String
        if let resolved = realpath(bundleURL.path, nil) {
            targetPath = String(cString: resolved)
            free(resolved)
        } else {
            targetPath = bundleURL.path
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = [
            "-c",
            "i=0; while kill -0 \"$1\" 2>/dev/null && [ \"$i\" -lt 80 ]; do /bin/sleep 0.1; i=$((i+1)); done; /usr/bin/open \"$2\"",
            "_",
            String(ProcessInfo.processInfo.processIdentifier),
            targetPath,
        ]
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            NSApp.terminate(nil)
        } catch {
            // Preserve the running process if spawning the helper fails.
        }
    }

    static func cleanupStaleBackups(for bundleURL: URL = Bundle.main.bundleURL) {
        guard let resolved = realpath(bundleURL.path, nil) else { return }
        defer { free(resolved) }
        let destination = URL(fileURLWithPath: String(cString: resolved), isDirectory: true)
        let parent = destination.deletingLastPathComponent()
        let prefix = ".\(destination.deletingPathExtension().lastPathComponent)-backup-"
        guard let items = try? FileManager.default.contentsOfDirectory(
            at: parent,
            includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey],
            options: []
        ) else { return }
        for item in items where item.lastPathComponent.hasPrefix(prefix) {
            let values = try? item.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
            if values?.isDirectory == true && values?.isSymbolicLink == false {
                try? FileManager.default.removeItem(at: item)
            }
        }
    }

    static func compareVersions(currentVersion: String, currentBuild: String,
                                candidateVersion: String, candidateBuild: String) -> Bool? {
        guard let oldBuild = UInt64(currentBuild),
              let newBuild = UInt64(candidateBuild),
              let oldSemVer = LumenSemVer.parse(currentVersion),
              let newSemVer = LumenSemVer.parse(candidateVersion) else {
            return nil
        }
        return newBuild > oldBuild && newSemVer >= oldSemVer
    }

    static func parseAndCompareManifest(
        _ data: Data,
        transport: UpdateTransport,
        channel: UpdateChannel = .stable,
        currentVersion: String? = nil,
        currentBuild: String? = nil
    ) throws -> LumenRelease? {
        let release = try JSONDecoder().decode(LumenRelease.self, from: data)
        let current = Bundle.main.infoDictionary ?? [:]
        guard let oldVersion = currentVersion ?? (current["CFBundleShortVersionString"] as? String),
              let oldBuild = currentBuild ?? (current["CFBundleVersion"] as? String),
              let newSemVer = LumenSemVer.parse(release.version),
              let shouldOffer = compareVersions(
                  currentVersion: oldVersion,
                  currentBuild: oldBuild,
                  candidateVersion: release.version,
                  candidateBuild: release.build
              ),
              release.sha256.range(of: #"\A[0-9a-fA-F]{64}\z"#, options: .regularExpression) != nil,
              transport.allows(release.url) else { throw UpdateError("Invalid release manifest.") }
        if channel == .stable && !newSemVer.pre.isEmpty {
            return nil
        }
        return shouldOffer ? release : nil
    }

    private func downloadBytes(
        _ url: URL,
        limit: Int,
        message: String,
        headers: [String: String] = [:]
    ) async throws -> Data {
        var request = URLRequest(url: url)
        for (field, value) in headers {
            request.setValue(value, forHTTPHeaderField: field)
        }
        let file = try await download(request)
        defer { try? FileManager.default.removeItem(at: file) }
        let input = try FileHandle(forReadingFrom: file)
        defer { try? input.close() }
        guard let bytes = try input.read(upToCount: limit + 1), bytes.count <= limit else {
            throw UpdateError(message)
        }
        return bytes
    }

    #if LUMEN_SMOKE
    func install(_ release: LumenRelease, smokeFailAfterSwap: Bool = false) async throws -> URL {
        try await installRelease(release) {
            if self.transport.loopbackOnly && smokeFailAfterSwap {
                throw UpdateError("Simulated post-swap failure.")
            }
        }
    }
    #else
    func install(_ release: LumenRelease) async throws -> URL {
        try await installRelease(release)
    }
    #endif

    private func installRelease(_ release: LumenRelease, afterVerify: () throws -> Void = {}) async throws -> URL {
        let mode = runningSigningMode()
        switch mode {
        case .releaseSigned:
            break
        case .localSigner, .adHoc:
            guard isPinnedCommunityReleaseURL(release.url) else {
                throw UpdateError("In-app community updates must come from official GitHub Releases.")
            }
        }

        let archive = try await download(release.url)
        defer { try? FileManager.default.removeItem(at: archive) }
        guard try Self.digest(archive) == release.sha256.lowercased() else {
            throw UpdateError("The download's SHA-256 does not match the signed manifest.")
        }

        // realpath retains /private on macOS, so libarchive sees no system symlink in the staging prefix.
        guard let resolved = realpath(bundle.path, nil) else { throw Self.fileError() }
        defer { free(resolved) }
        let destination = URL(fileURLWithPath: String(cString: resolved), isDirectory: true)
        let parent = destination.deletingLastPathComponent()
        // Same destination lock and same-volume backup layout as install-app.py.
        let lock = open(parent.appendingPathComponent(".\(destination.lastPathComponent).install.lock").path,
                        O_CREAT | O_RDWR | O_NOFOLLOW | O_NONBLOCK, 0o600)
        guard lock >= 0 else { throw Self.fileError() }
        defer { close(lock) }
        guard flock(lock, LOCK_EX | LOCK_NB) == 0 else { throw Self.fileError() }
        var template = Array(parent.appendingPathComponent(".\(destination.deletingPathExtension().lastPathComponent)-backup-XXXXXX").path.utf8CString)
        guard mkdtemp(&template) != nil else { throw Self.fileError() }
        let work = URL(fileURLWithPath: String(cString: template), isDirectory: true)
        var keepBackup = false
        defer { if !keepBackup { try? FileManager.default.removeItem(at: work) } }
        try Self.extractZIP(archive, into: work)
        let staged = work.appendingPathComponent("Lumen.app", isDirectory: true)
        let kind = try staged.resourceValues(forKeys: [.isSymbolicLinkKey, .isDirectoryKey])
        guard kind.isDirectory == true, kind.isSymbolicLink == false else {
            throw UpdateError("The archive must contain a Lumen.app directory.")
        }
        Self.clearQuarantine(at: staged)
        switch mode {
        case let .releaseSigned(requirement, _):
            try Self.verify(staged, requirement, release)
        case let .localSigner(requirement, _, signerName):
            try Self.verifyCommunityBundle(staged, release)
            try Self.resignWithLocalSigner(staged, identity: signerName)
            try Self.verify(staged, requirement, release)
        case .adHoc:
            try Self.verifyCommunityBundle(staged, release)
        }
        try Self.swap(staged, destination)
        keepBackup = true
        do {
            switch mode {
            case let .releaseSigned(requirement, _), let .localSigner(requirement, _, _):
                try Self.verify(destination, requirement, release)
            case .adHoc:
                try Self.verifyCommunityBundle(destination, release)
            }
            try afterVerify()
        } catch {
            do { try Self.swap(staged, destination) }
            catch { throw UpdateError("Update verification and rollback failed. The previous app is at \(staged.path).") }
            keepBackup = false
            throw UpdateError("Update verification failed; the previous app was restored. \(error.localizedDescription)")
        }
        return staged
    }

    private func download(_ url: URL) async throws -> URL {
        try await download(URLRequest(url: url))
    }

    private func download(_ request: URLRequest) async throws -> URL {
        guard let url = request.url, transport.allows(url) else { throw UpdateError("Update URLs must use HTTPS.") }
        let (file, response) = try await session.download(for: request)
        guard let http = response as? HTTPURLResponse,
              let finalURL = http.url, transport.allows(finalURL) else {
            try? FileManager.default.removeItem(at: file)
            throw DownloadError.message("The update server did not return a download.")
        }
        guard http.statusCode == 200 else {
            try? FileManager.default.removeItem(at: file)
            if http.statusCode == 404 {
                throw DownloadError.notFound
            }
            throw DownloadError.message("The update server did not return a download.")
        }
        return file
    }

    private func runningSigningMode() -> SigningMode {
        guard let (requirement, certificate) = try? runningIdentity() else {
            return .adHoc
        }
        var commonName: CFString?
        if SecCertificateCopyCommonName(certificate, &commonName) == errSecSuccess,
           let name = commonName as String?,
           Self.localSignerCommonNames.contains(name) {
            return .localSigner(requirement, certificate, name)
        }
        return .releaseSigned(requirement, certificate)
    }

    private func runningIdentity() throws -> (SecRequirement, SecCertificate) {
        var running: SecCode?
        var code: SecStaticCode?
        var requirement: SecRequirement?
        guard SecCodeCopySelf([], &running) == errSecSuccess, let running,
              SecCodeCopyStaticCode(running, [], &code) == errSecSuccess, let code,
              SecCodeCopyDesignatedRequirement(code, [], &requirement) == errSecSuccess, let requirement,
              let certificate = (try Self.signingInfo(code)[kSecCodeInfoCertificates as String] as? [SecCertificate])?.first else {
            throw UpdateError("In-app updates require a release-signed copy of Lumen.")
        }
        return (requirement, certificate)
    }

    private static func signedContent(_ cms: Data, _ certificate: SecCertificate) throws -> Data {
        var decoder: CMSDecoder?
        var count = 0
        var status = CMSSignerStatus.unsigned
        var signer: SecCertificate?
        var content: CFData?
        // Verify the CMS signature; the running app's leaf is the trust anchor, not a public CA lookup.
        guard !cms.isEmpty, CMSDecoderCreate(&decoder) == errSecSuccess, let decoder,
              cms.withUnsafeBytes({ CMSDecoderUpdateMessage(decoder, $0.baseAddress!, $0.count) }) == errSecSuccess,
              CMSDecoderFinalizeMessage(decoder) == errSecSuccess,
              CMSDecoderGetNumSigners(decoder, &count) == errSecSuccess, count == 1,
              CMSDecoderCopySignerStatus(decoder, 0, SecPolicyCreateBasicX509(), false, &status, nil, nil) == errSecSuccess,
              status == .valid,
              CMSDecoderCopySignerCert(decoder, 0, &signer) == errSecSuccess, let signer,
              SecCertificateCopyData(signer) as Data == SecCertificateCopyData(certificate) as Data,
              CMSDecoderCopyContent(decoder, &content) == errSecSuccess, let content else {
            throw UpdateError("The release manifest's signature does not match this installation.")
        }
        return content as Data
    }

    private static func signingInfo(_ code: SecStaticCode) throws -> [String: Any] {
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let values = info as? [String: Any] else { throw UpdateError("Cannot read the app's signing information.") }
        return values
    }

    private static func verify(_ url: URL, _ requirement: SecRequirement, _ release: LumenRelease) throws {
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code,
              SecStaticCodeCheckValidity(code, validation, requirement) == errSecSuccess else {
            throw UpdateError("The update app's signature does not satisfy this installation's signing requirement.")
        }
        let info = try signingInfo(code)[kSecCodeInfoPList as String] as? [String: Any]
        guard info?["CFBundleShortVersionString"] as? String == release.version,
              info?["CFBundleVersion"] as? String == release.build else {
            throw UpdateError("The signed app version does not match the manifest.")
        }
    }

    private static func verifyCommunityBundle(_ url: URL, _ release: LumenRelease) throws {
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code,
              SecStaticCodeCheckValidity(code, validation, nil) == errSecSuccess else {
            throw UpdateError("The downloaded Lumen.app bundle failed macOS code-signature integrity verification.")
        }
        let info = try signingInfo(code)[kSecCodeInfoPList as String] as? [String: Any]
        guard info?["CFBundleIdentifier"] as? String == bundleIdentifier,
              info?["CFBundleShortVersionString"] as? String == release.version,
              info?["CFBundleVersion"] as? String == release.build else {
            throw UpdateError("The downloaded app bundle identifier or version does not match the manifest.")
        }
    }

    private static func clearQuarantine(at url: URL) {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/xattr")
        proc.arguments = ["-dr", "com.apple.quarantine", url.path]
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        try? proc.run()
        proc.waitUntilExit()
    }

    private static func resignWithLocalSigner(_ bundleURL: URL, identity: String = localSignerCommonName) throws {
        let resources = bundleURL.appendingPathComponent("Contents/Resources", isDirectory: true)
        let helpers: [(URL, String)] = [
            (resources.appendingPathComponent("lumen"), "\(bundleIdentifier).engine"),
            (resources.appendingPathComponent("LumenPdfExtractor"), "\(bundleIdentifier).pdf"),
            (resources.appendingPathComponent("LumenImageOcrExtractor"), "\(bundleIdentifier).image-ocr"),
        ]
        var targets: [(URL, String)] = helpers.filter { FileManager.default.fileExists(atPath: $0.0.path) }
        targets.append((bundleURL, bundleIdentifier))
        for (target, identifier) in targets {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: "/usr/bin/codesign")
            proc.arguments = [
                "--force",
                "--sign", identity,
                "--timestamp=none",
                "--identifier", identifier,
                target.path,
            ]
            proc.standardInput = FileHandle.nullDevice
            let errPipe = Pipe()
            proc.standardOutput = FileHandle.nullDevice
            proc.standardError = errPipe
            try proc.run()
            proc.waitUntilExit()
            guard proc.terminationStatus == 0 else {
                let msg = String(data: errPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
                throw UpdateError("Local code re-signing failed for \(target.lastPathComponent): \(msg.trimmingCharacters(in: .whitespacesAndNewlines))")
            }
        }
    }

    private static func digest(_ file: URL) throws -> String {
        let input = try FileHandle(forReadingFrom: file)
        defer { try? input.close() }
        var hash = SHA256()
        while let bytes = try input.read(upToCount: 1 << 20), !bytes.isEmpty { hash.update(data: bytes) }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }

    private static func extractZIP(_ file: URL, into work: URL) throws {
        guard let archive = archive_read_new() else { throw UpdateError("Could not open the ZIP reader.") }
        defer { _ = archive_read_free(archive) }
        func failure() -> UpdateError {
            let detail = archive_error_string(archive).map { String(cString: $0) } ?? "Unexpected ZIP entry."
            return UpdateError("Could not extract the Lumen.app ZIP archive: \(detail)")
        }
        guard archive_read_support_format_zip(archive) == ARCHIVE_OK,
              archive_read_open_filename(archive, file.path, 64 * 1024) == ARCHIVE_OK else { throw failure() }
        var entry: OpaquePointer?
        while true {
            let status = archive_read_next_header(archive, &entry)
            if status == ARCHIVE_EOF { break }
            guard status == ARCHIVE_OK, let entry, let raw = archive_entry_pathname(entry),
                  let path = String(validatingUTF8: raw), path == "Lumen.app" || path.hasPrefix("Lumen.app/") else { throw failure() }
            archive_entry_set_pathname(entry, work.path + "/" + path)
            guard archive_read_extract(archive, entry, ARCHIVE_EXTRACT_NO_OVERWRITE | ARCHIVE_EXTRACT_SECURE_SYMLINKS |
                                       ARCHIVE_EXTRACT_SECURE_NODOTDOT) == ARCHIVE_OK else { throw failure() }
        }
    }

    private static func swap(_ a: URL, _ b: URL) throws {
        guard renamex_np(a.path, b.path, UInt32(RENAME_SWAP)) == 0 else { throw fileError() }
    }

    private static func fileError() -> POSIXError { POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
}

final class UpdateTransport: NSObject, URLSessionTaskDelegate {
    let loopbackOnly: Bool
    init(loopbackOnly: Bool) { self.loopbackOnly = loopbackOnly }

    func allows(_ url: URL) -> Bool {
        guard let host = url.host?.lowercased(), !host.isEmpty, url.user == nil, url.password == nil else { return false }
        let scheme = url.scheme?.lowercased()
        if loopbackOnly { return ["127.0.0.1", "localhost"].contains(host) && ["http", "https"].contains(scheme) }
        return scheme == "https"
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(request.url.map(allows) == true ? request : nil)
    }
}

@MainActor
final class UpdateSettings: ObservableObject {
    static let checkInterval: TimeInterval = 24 * 60 * 60
    private static let autoCheckKey = "updates.autoCheck.v1"
    private static let lastCheckKey = "updates.lastCheckAt.v1"
    private static let channelKey = "updates.channel.v1"
    private nonisolated static let defaultPollInterval: Duration = .seconds(6 * 60 * 60)

    @Published var autoCheckUpdates: Bool {
        didSet {
            defaults.set(autoCheckUpdates, forKey: Self.autoCheckKey)
            if !autoCheckUpdates {
                autoCheckTask?.cancel()
                autoCheckTask = nil
            } else if autoChecksStarted, autoCheckTask == nil {
                scheduleAutoChecks(initialDelay: .seconds(30), pollInterval: activePollInterval)
            }
        }
    }
    @Published var updateChannel: UpdateChannel {
        didSet {
            guard updateChannel != oldValue else { return }
            defaults.set(updateChannel.rawValue, forKey: Self.channelKey)
            release = nil
            checked = false
            error = nil
        }
    }
    @Published private(set) var lastUpdateCheckAt: Date?
    @Published private(set) var release: LumenRelease?
    @Published private(set) var busy = false
    @Published private(set) var checked = false
    @Published private(set) var error: String?
    @Published private(set) var backup: URL?
    @Published private(set) var canInstallInPlace: Bool
    let isAdHocBuild: Bool

    private let defaults: UserDefaults
    private let updater: LauncherUpdater
    private let relaunch: @MainActor (URL) -> Void
    private var activeTask: Task<Void, Never>?
    private var autoCheckTask: Task<Void, Never>?
    private var autoChecksStarted = false
    private var activePollInterval: Duration = defaultPollInterval

    init(defaults: UserDefaults = .standard,
         updater: LauncherUpdater = LauncherUpdater(),
         relaunch: @escaping @MainActor (URL) -> Void = { LauncherUpdater.relaunchBundle(at: $0) }) {
        self.defaults = defaults
        self.updater = updater
        self.relaunch = relaunch
        self.canInstallInPlace = true
        self.isAdHocBuild = !updater.isReleaseSigned() && !updater.isLocalSignerSigned()
        self.autoCheckUpdates = defaults.object(forKey: Self.autoCheckKey) as? Bool ?? true
        if let rawChannel = defaults.string(forKey: Self.channelKey),
           let channel = UpdateChannel(rawValue: rawChannel) {
            self.updateChannel = channel
        } else {
            self.updateChannel = .stable
        }
        if let timestamp = defaults.object(forKey: Self.lastCheckKey) as? Double {
            self.lastUpdateCheckAt = Date(timeIntervalSince1970: timestamp)
        }
    }

    deinit {
        autoCheckTask?.cancel()
        activeTask?.cancel()
    }

    func shouldAutoCheck(now: Date = Date()) -> Bool {
        guard autoCheckUpdates else { return false }
        guard let lastUpdateCheckAt else { return true }
        return now.timeIntervalSince(lastUpdateCheckAt) >= Self.checkInterval
    }

    func startAutomaticChecks(initialDelay: Duration = .seconds(30),
                              pollInterval: Duration = defaultPollInterval) {
        guard !autoChecksStarted else { return }
        autoChecksStarted = true
        activePollInterval = pollInterval
        guard autoCheckUpdates else { return }
        scheduleAutoChecks(initialDelay: initialDelay, pollInterval: pollInterval)
    }

    func check() {
        run(userInitiated: true) {
            try await self.performCheck()
        }
    }

    func checkIfIdle() {
        guard !busy, backup == nil, release == nil else { return }
        check()
    }

    func install() {
        installAndRelaunch()
    }

    func installAndRelaunch() {
        guard canInstallInPlace, let release else { return }
        run(userInitiated: true) {
            let previous = try await self.updater.install(release)
            self.backup = previous
            self.relaunch(self.updater.bundleURL)
        }
    }

    func openReleasePage() {
        NSWorkspace.shared.open(LauncherUpdater.releasePageURL(for: release))
    }

    func waitForIdle() async {
        await activeTask?.value
    }

    private func scheduleAutoChecks(initialDelay: Duration, pollInterval: Duration) {
        autoCheckTask?.cancel()
        autoCheckTask = Task { [weak self] in
            do { try await Task.sleep(for: initialDelay) } catch { return }
            while !Task.isCancelled {
                guard let self else { return }
                if self.shouldAutoCheck(), !self.busy, self.backup == nil {
                    self.run(userInitiated: false) {
                        try await self.performCheck()
                    }
                    await self.activeTask?.value
                }
                do { try await Task.sleep(for: pollInterval) } catch { return }
            }
        }
    }

    private func performCheck() async throws {
        let channel = updateChannel
        self.release = nil
        self.checked = false
        let result = try await updater.checkForUpdates(channel: channel)
        guard self.updateChannel == channel else { return }
        self.release = result.release
        self.canInstallInPlace = result.installableInPlace
        self.checked = true
        let now = Date()
        self.lastUpdateCheckAt = now
        self.defaults.set(now.timeIntervalSince1970, forKey: Self.lastCheckKey)
    }

    private func run(userInitiated: Bool, _ action: @escaping @MainActor () async throws -> Void) {
        guard !busy, backup == nil else { return }
        busy = true
        if userInitiated { error = nil }
        activeTask = Task { @MainActor in
            defer { busy = false }
            do { try await action() }
            catch {
                if userInitiated { self.error = error.localizedDescription }
            }
        }
    }
}
