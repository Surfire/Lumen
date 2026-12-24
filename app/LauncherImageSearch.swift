import Darwin
import SwiftUI

struct ImageSearchScope: Decodable {
    let root: String?
    /// Present once image indexing follows the unified `content_roots` scope.
    let roots: [String]?
    let vectors: Int

    init(root: String?, roots: [String]? = nil, vectors: Int) {
        self.root = root
        self.roots = roots
        self.vectors = vectors
    }

    var hasFolders: Bool { root != nil || !(roots ?? []).isEmpty }
}

@MainActor
final class LauncherImageSearch: ObservableObject {
    private struct Batch: Decodable {
        let indexed: Int
        let reused: Int
        let limited: Bool
        let next_after: String?
    }

    @Published private(set) var scope: ImageSearchScope?
    @Published private(set) var projector: URL?
    @Published private(set) var loading = false
    @Published private(set) var building = false
    @Published private(set) var checked = 0
    @Published private(set) var indexedInCurrentBuild = 0
    @Published private(set) var buildStartVectors = 0
    @Published private(set) var limited = false
    @Published private(set) var failed = false

    private let engine: LauncherEngine
    private let defaults: UserDefaults?
    /// True only when the user picked a projector; the installed default is detected instead of stored.
    private(set) var customProjector = false
    private var readAttempted = false
    private var process: Process?
    private var generation = 0
    // A pass can span multiple turns interleaved with text embedding.
    private var resumeAfter: String?
    private var addedInPass = false
    private(set) var noProgressExhausted = false
    private(set) var lastBuildWasBounded = false
    var onBuildFinished: (() -> Void)?

    init(engine: LauncherEngine, defaults: UserDefaults?) {
        self.engine = engine
        self.defaults = defaults
        projector = defaults?.string(forKey: "launcher.imageProjector.v1").map { URL(fileURLWithPath: $0) }
        customProjector = projector != nil
        adoptInstalledProjector()
    }

    // Vectors exist only for folders inside the unified content scope, so they alone mark readiness.
    var readyProjector: URL? { !loading && (scope?.vectors ?? 0) > 0 ? projector : nil }
    var canAutoBuild: Bool {
        projector != nil && !customProjector && !loading && !building && !failed && !noProgressExhausted
    }

    func clearFailure() {
        failed = false
        noProgressExhausted = false
        resumeAfter = nil
    }

    /// Synchronizes image scope from unified `lumen status` coverage without overwriting legacy `image-scope` picks.
    func applyCoverage(_ coverage: ImageCoverage?, contentRoots: [String]) {
        guard !building, let coverage else { return }
        let roots = coverage.enabled ? contentRoots : []
        let reset = !coverage.enabled || !coverage.pending || coverage.limited || roots != (scope?.roots ?? [])
        if reset { resumeAfter = nil }
        guard coverage.enabled || scope?.root == nil else { return }
        if reset || coverage.vectors != (scope?.vectors ?? 0) {
            noProgressExhausted = false
        }
        scope = ImageSearchScope(root: roots.first, roots: roots, vectors: coverage.vectors)
        limited = coverage.limited
        readAttempted = true
    }

    /// Uses the one-click installed `Gemma2/mmproj-embeddinggemma-2-Q8_0.gguf` unless the user picked another file.
    func adoptInstalledProjector() {
        guard !customProjector, !building, let home = engine.installedGemmaHome else { return }
        let installed = GemmaAssetManager.installedProjector(home: home)
        guard installed != projector else { return }
        if projector != nil { engine.closeImages() }
        if projector != nil || engine.hasSemanticLane {
            engine.closeSemantic()
        }
        projector = installed
        clearFailure()
    }

    func ensureStatus() {
        guard !readAttempted else { return }
        adoptInstalledProjector()
        refresh()
    }

    private func refresh() {
        guard engine.hasDatabase, !loading else { return }
        readAttempted = true
        loading = true
        engine.imageStatus { [weak self] response in
            guard let self else { return }
            self.loading = false
            if response.succeeded { self.scope = try? JSONDecoder().decode(ImageSearchScope.self, from: response.output) }
        }
    }

    func setProjector(_ url: URL) {
        guard !building, url.isFileURL else { return }
        engine.closeImages()
        projector = url
        customProjector = true
        clearFailure()
        defaults?.set(url.path, forKey: "launcher.imageProjector.v1")
    }

    func setFolder(_ url: URL?) {
        guard !loading, !building, engine.hasDatabase else { return }
        engine.closeImages()
        if !customProjector && engine.hasSemanticLane {
            engine.closeSemantic()
        }
        loading = true
        clearFailure()
        let command = url.map { ["image-scope", "--", IndexScope.folderPath($0)] } ?? ["image-scope", "--clear"]
        _ = engine.run(command) { [weak self] response in
            guard let self else { return }
            self.loading = false
            guard response.succeeded, let scope = try? JSONDecoder().decode(ImageSearchScope.self, from: response.output)
            else { self.failed = true; return }
            self.scope = scope
            self.readAttempted = true
            self.checked = 0
            self.limited = false
        }
    }

    func liveVectors(reported: Int) -> Int {
        building ? max(reported, buildStartVectors + indexedInCurrentBuild) : reported
    }

    static func formatProgressDescription(
        liveVectors: Int,
        addedInBuild: Int,
        checkedInBuild: Int,
        chinese: Bool
    ) -> String {
        if liveVectors > 0 {
            if addedInBuild > 0 {
                return chinese
                    ? "已索引 \(liveVectors.formatted()) 张 · 本轮新增 \(addedInBuild.formatted()) 张"
                    : "Indexed \(liveVectors.formatted()) images · +\(addedInBuild.formatted()) new"
            }
            return chinese
                ? "已索引 \(liveVectors.formatted()) 张 · 正在检查新增（已复核 \(checkedInBuild.formatted()) 张）"
                : "Indexed \(liveVectors.formatted()) images · checking new (\(checkedInBuild.formatted()) checked)"
        }
        return chinese
            ? "正在索引 · 已处理 \(checkedInBuild.formatted()) 张"
            : "Indexing · \(checkedInBuild.formatted()) prepared"
    }

    static func formatProgressPill(
        liveVectors: Int,
        addedInBuild: Int,
        checkedInBuild: Int,
        chinese: Bool
    ) -> String {
        if liveVectors > 0 {
            if addedInBuild > 0 {
                return chinese ? "增量索引 +\(addedInBuild.formatted())" : "Updating +\(addedInBuild.formatted())"
            }
            return chinese ? "检查新增中" : "Checking New"
        }
        return chinese ? "索引中 \(checkedInBuild.formatted())" : "Indexing \(checkedInBuild.formatted())"
    }

    func progressDescription(reportedVectors: Int, chinese: Bool) -> String {
        Self.formatProgressDescription(
            liveVectors: liveVectors(reported: reportedVectors),
            addedInBuild: indexedInCurrentBuild,
            checkedInBuild: checked,
            chinese: chinese
        )
    }

    func progressPillText(reportedVectors: Int, chinese: Bool) -> String {
        Self.formatProgressPill(
            liveVectors: liveVectors(reported: reportedVectors),
            addedInBuild: indexedInCurrentBuild,
            checkedInBuild: checked,
            chinese: chinese
        )
    }

    func build(maxBatches: Int? = nil, existingVectors: Int? = nil) {
        guard let projector, !loading, !building else { return }
        generation += 1
        building = true
        buildStartVectors = max(existingVectors ?? 0, scope?.vectors ?? 0)
        checked = 0
        indexedInCurrentBuild = 0
        let cursor = resumeAfter
        if cursor == nil { addedInPass = false }
        clearFailure()
        limited = false
        if engine.supportsStreamingBatches {
            streamBuild(after: cursor, projector: projector, generation: generation, maxBatches: maxBatches)
        } else {
            batch(after: cursor, projector: projector, generation: generation, remainingBatches: maxBatches)
        }
    }

    func stop(refreshStatus: Bool = true) {
        guard building else { return }
        generation += 1
        if process?.isRunning == true { process?.terminate() }
        process = nil
        building = false
        if refreshStatus { refresh() }
    }

    func stopAndWait() async {
        generation += 1
        let active = process
        process = nil
        building = false
        if let active {
            await LauncherEngine.terminateAndWait(active)
        }
        await engine.closeImagesAndWait()
    }

    func handleProjectorUninstalled() {
        engine.closeImages()
        if engine.hasSemanticLane {
            engine.closeSemantic()
        }
        if !customProjector {
            adoptInstalledProjector()
            return
        }
        if let home = engine.installedGemmaHome, let projector {
            let homePrefix = home.standardizedFileURL.path + "/"
            if projector.standardizedFileURL.path.hasPrefix(homePrefix) {
                customProjector = false
                defaults?.removeObject(forKey: "launcher.imageProjector.v1")
                self.projector = nil
                clearFailure()
            }
        }
    }

    private func finishBuild(succeeded: Bool, resumeAfter cursor: String? = nil) {
        resumeAfter = cursor
        lastBuildWasBounded = cursor != nil
        addedInPass = addedInPass || indexedInCurrentBuild > 0
        noProgressExhausted = succeeded && cursor == nil && !addedInPass && !limited
        if let onBuildFinished {
            onBuildFinished()
        } else {
            refresh()
        }
    }

    private func streamBuild(after cursor: String?, projector: URL, generation: Int, maxBatches: Int?) {
        let args = engine.imageIndexArguments(projector: projector, after: cursor, stream: true)
        var sawBatch = false
        var batchesSeen = 0
        process = engine.run(args, onLine: { [weak self] line in
            guard let self, self.generation == generation,
                  let batch = try? JSONDecoder().decode(Batch.self, from: line) else { return }
            sawBatch = true
            batchesSeen += 1
            self.indexedInCurrentBuild += batch.indexed
            self.checked += batch.indexed + batch.reused
            self.limited = batch.limited
            if let maxBatches, batchesSeen >= maxBatches, !batch.limited,
               let next = batch.next_after, next != cursor {
                self.generation += 1
                self.process?.terminate()
                self.process = nil
                self.building = false
                self.finishBuild(succeeded: true, resumeAfter: next)
            }
        }, priority: .background) { [weak self] response in
            guard let self, self.generation == generation else { return }
            self.process = nil
            self.building = false
            let ok = response.succeeded && sawBatch
            if !ok {
                self.failed = true
            }
            self.finishBuild(succeeded: ok)
        }
        if let process { _ = setpriority(PRIO_PROCESS, UInt32(process.processIdentifier), 10) }
    }

    private func batch(after cursor: String?, projector: URL, generation: Int, remainingBatches: Int? = nil) {
        let args = engine.imageIndexArguments(projector: projector, after: cursor, stream: false)
        process = engine.run(args, priority: .background) { [weak self] response in
            guard let self, self.generation == generation else { return }
            self.process = nil
            guard response.succeeded, let batch = try? JSONDecoder().decode(Batch.self, from: response.output) else {
                self.building = false
                self.failed = true
                self.finishBuild(succeeded: false)
                return
            }
            self.indexedInCurrentBuild += batch.indexed
            self.checked += batch.indexed + batch.reused
            self.limited = batch.limited
            let exhaustedLimit = remainingBatches.map { $0 <= 1 } ?? false
            let continuation = batch.limited || batch.next_after == cursor ? nil : batch.next_after
            if !exhaustedLimit, let next = continuation {
                self.batch(after: next, projector: projector, generation: generation,
                           remainingBatches: remainingBatches.map { $0 - 1 })
            } else {
                self.building = false
                self.finishBuild(succeeded: true, resumeAfter: continuation)
            }
        }
        if let process { _ = setpriority(PRIO_PROCESS, UInt32(process.processIdentifier), 10) }
    }
}

/// Image-embedding status inside the unified Semantic & Content Index card; folders come from `content_roots`.
struct LauncherImageSettings: View {
    @ObservedObject var launcher: Launcher
    @ObservedObject private var indexStatus: IndexStatusState
    @ObservedObject var images: LauncherImageSearch

    init(launcher: Launcher, images: LauncherImageSearch) {
        self.launcher = launcher
        _indexStatus = ObservedObject(wrappedValue: launcher.indexStatus)
        self.images = images
    }

    var body: some View {
        let coverage = indexStatus.imageCoverage
        let vectors = coverage?.enabled == true ? (coverage?.vectors ?? 0) : (images.scope?.vectors ?? coverage?.vectors ?? 0)
        let isLimited = coverage?.limited == true || images.limited
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent(launcher.t("图像画面", "Image Pixels")) {
                if images.building {
                    Text(images.progressDescription(reportedVectors: vectors, chinese: launcher.zh))
                } else if images.projector == nil {
                    Text(launcher.t("需要图像多模态模型", "Needs the image multimodal model")).foregroundStyle(.secondary)
                } else if let coverage, coverage.enabled, coverage.vectors > 0, coverage.pending, !isLimited {
                    Text(launcher.t("已索引 \(vectors) 张 · 后台队列待处理", "Indexed \(vectors) images · more pending"))
                        .foregroundStyle(.secondary)
                } else {
                    Text(launcher.t("已索引 \(vectors) 张", "Indexed \(vectors) images"))
                        .foregroundStyle(.secondary)
                }
            }
            if images.failed { Text(launcher.t("图像索引失败。请检查目录和图像模型。", "Image indexing failed. Check the folders and image model, then retry.")).foregroundStyle(.secondary) }
            if let coverage, isLimited, coverage.vector_limit > 0 {
                Text(launcher.t("已达图像索引容量上限（\(coverage.vector_limit) 张）", "Image index limit reached (\(coverage.vector_limit) images)")).foregroundStyle(.secondary)
            } else if isLimited {
                Text(launcher.t("已达图像索引容量上限。", "The image index is at its storage limit.")).foregroundStyle(.secondary)
            }
        }
    }
}
