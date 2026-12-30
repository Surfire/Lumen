import AppKit
import Darwin
import Foundation
import os
import SwiftUI

enum FileDragSession {
    static let logger = Logger(subsystem: "io.github.surfire.lumen", category: "FileDrag")
    static let maxDraggedFiles = 32
    static let maxCachedDragImages = 8
    static let minimumDragDistance: CGFloat = 5.0
    static let panelFadeAlpha: CGFloat = 0.22
    static let panelFadeInset: CGFloat = -8.0

    private static let pngSignature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
    private static let stageOrderLock = NSLock()
    private static var stageSequenceCounter: UInt64 = 0
    private static var stageTouchSequenceByPath: [String: UInt64] = [:]

    static var defaultDragCacheDirectory: URL {
        FileManager.default.temporaryDirectory
            .appendingPathComponent("com.lumen.drag-cache-\(getuid())", isDirectory: true)
    }

    static func hasValidPNGMagic(_ data: Data) -> Bool {
        data.count >= pngSignature.count && data.starts(with: pngSignature)
    }

    /// Resolves single or multi-selected file paths into verified resident local file URLs.
    /// If `selectedPaths` contains `primaryPath`, validates and deduplicates all `selectedPaths`
    /// (keeping `primaryPath` first, capped at `maxDraggedFiles`); otherwise validates only `primaryPath`.
    /// Never includes non-resident or cloud-placeholder paths.
    static func resolveDragURLs(
        primaryPath: String,
        selectedPaths: [String],
        validator: (String) -> URL?
    ) -> [URL] {
        guard !primaryPath.isEmpty else { return [] }
        let candidates: [String]
        if selectedPaths.contains(primaryPath) {
            candidates = [primaryPath] + selectedPaths.filter { $0 != primaryPath }
        } else {
            candidates = [primaryPath]
        }

        var seenInputs = Set<String>()
        var seenCanonicalPaths = Set<String>()
        var resolved: [URL] = []
        resolved.reserveCapacity(min(candidates.count, maxDraggedFiles))

        for path in candidates {
            guard !path.isEmpty, seenInputs.insert(path).inserted else { continue }
            guard let url = validator(path) else { continue }
            let canonical = url.standardizedFileURL.path
            guard !canonical.isEmpty, seenCanonicalPaths.insert(canonical).inserted else { continue }
            resolved.append(url)
            if resolved.count >= maxDraggedFiles { break }
        }
        return resolved
    }

    /// Verifies that `path` exists locally on disk and is resident without triggering cloud materialization.
    static func residentDragURL(forPath path: String) -> URL? {
        guard !path.isEmpty else { return nil }
        let kind: String
        if SearchHit.statOnDisk(at: path, kind: "file", permitsDatalessLeaf: false) != nil {
            kind = "file"
        } else if SearchHit.statOnDisk(at: path, kind: "directory", permitsDatalessLeaf: false) != nil {
            kind = "directory"
        } else {
            return nil
        }

        let syntheticHit = SearchHit(
            path: path,
            name: (path as NSString).lastPathComponent,
            kind: kind,
            availability: "local",
            matched_by: "drag",
            snippet: nil,
            document_stamp: nil,
            pdf_page: nil
        )
        guard let url = LocalFile.dragURL(for: syntheticHit) else { return nil }
        let isPending = (try? LocalFile.withMaterializationDisabled {
            LocalFile.isUbiquitousPlaceholder(url)
        }) ?? true
        return isPending ? nil : url
    }

    /// Stages a clipboard image PNG to a private `0700` temp directory as `lumen-clip-<id>.png` (`0600`)
    /// strictly on-demand when a drag gesture starts, pruning older cached drag PNGs beyond 8 files.
    static func stageClipboardImageForDrag(
        id: Int64,
        pngData: Data,
        directory: URL = defaultDragCacheDirectory
    ) -> URL? {
        stageClipboardImage(
            id: id,
            pngData: pngData,
            directory: directory,
            protectedFilenames: []
        )
    }

    private static func stageClipboardImage(
        id: Int64,
        pngData: Data,
        directory: URL,
        protectedFilenames: Set<String>
    ) -> URL? {
        guard hasValidPNGMagic(pngData), directory.isFileURL else { return nil }
        let fm = FileManager.default
        let dirPath = directory.path
        guard !dirPath.isEmpty else { return nil }

        do {
            try fm.createDirectory(
                at: directory,
                withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
        } catch {
            return nil
        }

        var dirInfo = Darwin.stat()
        guard Darwin.lstat(dirPath, &dirInfo) == 0,
              (dirInfo.st_mode & S_IFMT) == S_IFDIR,
              dirInfo.st_uid == getuid(),
              Darwin.chmod(dirPath, 0o700) == 0 else {
            return nil
        }

        let targetFilename = "lumen-clip-\(id).png"
        let targetURL = directory.appendingPathComponent(targetFilename, isDirectory: false)
        let tempURL = directory.appendingPathComponent(
            ".\(targetFilename).\(UUID().uuidString).tmp",
            isDirectory: false
        )

        let fd = Darwin.open(
            tempURL.path,
            O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
            0o600
        )
        guard fd >= 0 else { return nil }

        let wroteAll: Bool = pngData.withUnsafeBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else { return false }
            var offset = 0
            while offset < rawBuffer.count {
                let written = Darwin.write(fd, base.advanced(by: offset), rawBuffer.count - offset)
                if written < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                if written == 0 { return false }
                offset += written
            }
            return Darwin.fchmod(fd, 0o600) == 0
        }
        _ = Darwin.close(fd)

        guard wroteAll, Darwin.rename(tempURL.path, targetURL.path) == 0 else {
            _ = Darwin.unlink(tempURL.path)
            return nil
        }

        let canonicalTarget = targetURL.standardizedFileURL.path
        noteStagedTouch(forCanonicalPath: canonicalTarget)
        pruneCachedDragImages(
            in: directory,
            keepingAtLeastFilename: targetFilename,
            protectedFilenames: protectedFilenames
        )
        return targetURL
    }

    private static func noteStagedTouch(forCanonicalPath path: String) {
        stageOrderLock.lock()
        defer { stageOrderLock.unlock() }
        stageSequenceCounter &+= 1
        stageTouchSequenceByPath[path] = stageSequenceCounter
    }

    private static func pruneCachedDragImages(
        in directory: URL,
        keepingAtLeastFilename currentFilename: String,
        protectedFilenames: Set<String>
    ) {
        let dirPath = directory.path
        guard let entries = try? FileManager.default.contentsOfDirectory(atPath: dirPath) else { return }

        struct CachedFile {
            let filename: String
            let fullPath: String
            let canonicalPath: String
            let sec: Int
            let nsec: Int
            let touchSeq: UInt64
        }

        let touchSnapshot: [String: UInt64] = {
            stageOrderLock.lock()
            defer { stageOrderLock.unlock() }
            return stageTouchSequenceByPath
        }()

        var candidates: [CachedFile] = []
        for entry in entries where entry.hasPrefix("lumen-clip-") && entry.hasSuffix(".png") {
            let fileURL = directory.appendingPathComponent(entry, isDirectory: false)
            var st = Darwin.stat()
            guard Darwin.lstat(fileURL.path, &st) == 0,
                  (st.st_mode & S_IFMT) == S_IFREG else { continue }
            let canonical = fileURL.standardizedFileURL.path
            candidates.append(CachedFile(
                filename: entry,
                fullPath: fileURL.path,
                canonicalPath: canonical,
                sec: st.st_mtimespec.tv_sec,
                nsec: st.st_mtimespec.tv_nsec,
                touchSeq: touchSnapshot[canonical] ?? 0
            ))
        }

        let keepCap = max(maxCachedDragImages, protectedFilenames.count + (protectedFilenames.contains(currentFilename) ? 0 : 1))
        guard candidates.count > keepCap else { return }

        candidates.sort { lhs, rhs in
            if lhs.touchSeq != rhs.touchSeq && lhs.touchSeq > 0 && rhs.touchSeq > 0 {
                if lhs.sec == rhs.sec && lhs.nsec == rhs.nsec {
                    return lhs.touchSeq > rhs.touchSeq
                }
            }
            if lhs.sec != rhs.sec { return lhs.sec > rhs.sec }
            if lhs.nsec != rhs.nsec { return lhs.nsec > rhs.nsec }
            if lhs.touchSeq != rhs.touchSeq { return lhs.touchSeq > rhs.touchSeq }
            return lhs.filename > rhs.filename
        }

        var kept = 0
        var removedCanonicalPaths: [String] = []
        for file in candidates {
            let isProtected = file.filename == currentFilename || protectedFilenames.contains(file.filename)
            if isProtected || kept < keepCap {
                kept += 1
            } else {
                _ = Darwin.unlink(file.fullPath)
                removedCanonicalPaths.append(file.canonicalPath)
            }
        }

        if !removedCanonicalPaths.isEmpty {
            stageOrderLock.lock()
            for path in removedCanonicalPaths {
                stageTouchSequenceByPath.removeValue(forKey: path)
            }
            stageOrderLock.unlock()
        }
    }

    /// Resolves single or multi-selected clipboard items (resident files and on-demand staged PNG images)
    /// into draggable local file URLs without touching cloud placeholders.
    static func resolveClipboardDragURLs(
        primaryItem: ClipboardItem,
        selectedClips: [ClipboardItem],
        imageLoader: (Int64) -> Data?,
        fileValidator: (String) -> URL? = residentDragURL(forPath:),
        cacheDirectory: URL = defaultDragCacheDirectory
    ) -> [URL] {
        guard primaryItem.isFile || primaryItem.isImage else { return [] }

        let candidates: [ClipboardItem]
        if selectedClips.count > 1, selectedClips.contains(where: { $0.id == primaryItem.id }) {
            candidates = [primaryItem] + selectedClips.filter { $0.id != primaryItem.id }
        } else {
            candidates = [primaryItem]
        }

        let draggableSlice = candidates.filter { $0.isFile || $0.isImage }
        let protectedNames = Set(
            draggableSlice
                .prefix(maxDraggedFiles)
                .filter(\.isImage)
                .map { "lumen-clip-\($0.id).png" }
        )

        func urlForClip(_ clip: ClipboardItem) -> URL? {
            if let path = clip.filePath {
                return fileValidator(path)
            }
            if clip.isImage {
                guard let png = imageLoader(clip.id) else { return nil }
                return stageClipboardImage(
                    id: clip.id,
                    pngData: png,
                    directory: cacheDirectory,
                    protectedFilenames: protectedNames
                )
            }
            return nil
        }

        guard let primaryURL = urlForClip(primaryItem) else { return [] }

        var seenIDs: Set<Int64> = [primaryItem.id]
        var seenCanonicalPaths: Set<String> = [primaryURL.standardizedFileURL.path]
        var urls: [URL] = [primaryURL]
        urls.reserveCapacity(min(draggableSlice.count, maxDraggedFiles))

        for clip in draggableSlice {
            if urls.count >= maxDraggedFiles { break }
            guard seenIDs.insert(clip.id).inserted else { continue }
            guard let url = urlForClip(clip) else { continue }
            let canonical = url.standardizedFileURL.path
            guard !canonical.isEmpty, seenCanonicalPaths.insert(canonical).inserted else { continue }
            urls.append(url)
        }
        return urls
    }

    static func shouldFadePanel(screenPoint: NSPoint, panelFrame: NSRect) -> Bool {
        !panelFrame.insetBy(dx: panelFadeInset, dy: panelFadeInset).contains(screenPoint)
    }

    static func shouldDismissAfterDrag(operation: NSDragOperation) -> Bool {
        !operation.isEmpty
    }

    // MARK: - Multi-Item NSDraggingItem Builder

    private static let dragIconSide: CGFloat = 40
    private static let maxVisibleStackLayers = 4
    private static let stackLayerOffset: CGFloat = 4

    @MainActor
    static func makeDraggingItems(for urls: [URL], anchor: NSPoint) -> [NSDraggingItem] {
        let capped = Array(urls.prefix(maxDraggedFiles))
        guard !capped.isEmpty else { return [] }

        let totalCount = capped.count
        let badgeImageAndSize: (image: NSImage, size: NSSize)? = totalCount > 1
            ? makeCountBadgeImage(count: totalCount)
            : nil

        return capped.enumerated().map { index, url in
            let draggingItem = NSDraggingItem(pasteboardWriter: url as NSURL)
            let layer = min(index, maxVisibleStackLayers - 1)
            let dx = CGFloat(layer) * stackLayerOffset
            let dy = -CGFloat(layer) * stackLayerOffset
            let frame = NSRect(
                x: anchor.x - dragIconSide / 2 + dx,
                y: anchor.y - dragIconSide / 2 + dy,
                width: dragIconSide,
                height: dragIconSide
            )
            draggingItem.draggingFrame = frame

            if index < maxVisibleStackLayers {
                let isDir = url.hasDirectoryPath
                let rawIcon: NSImage
                if let cached = FileIconCache.cachedIconImage(for: url.path, directory: isDir) {
                    rawIcon = cached
                } else {
                    rawIcon = FileIconCache.fallbackSymbolImage(
                        forFileName: url.lastPathComponent,
                        directory: isDir,
                        size: dragIconSide
                    )
                    let warmPath = url.path
                    Task.detached(priority: .utility) {
                        _ = await FileIconCache.shared.icon(for: warmPath, directory: isDir)
                    }
                }
                let iconImage = makeRenderedIconImage(from: rawIcon, side: dragIconSide)
                let iconComponent = NSDraggingImageComponent(key: .icon)
                iconComponent.contents = iconImage
                iconComponent.frame = NSRect(x: 0, y: 0, width: dragIconSide, height: dragIconSide)

                if index == 0, let badge = badgeImageAndSize {
                    let badgeComponent = NSDraggingImageComponent(key: .label)
                    badgeComponent.contents = badge.image
                    badgeComponent.frame = NSRect(
                        x: dragIconSide - badge.size.width + 8,
                        y: dragIconSide - badge.size.height + 6,
                        width: badge.size.width,
                        height: badge.size.height
                    )
                    draggingItem.imageComponentsProvider = { [iconComponent, badgeComponent] }
                } else {
                    draggingItem.imageComponentsProvider = { [iconComponent] }
                }
            } else {
                let placeholderImage = transparentPlaceholderImage()
                let hiddenComponent = NSDraggingImageComponent(key: .icon)
                hiddenComponent.contents = placeholderImage
                hiddenComponent.frame = NSRect(x: 0, y: 0, width: 1, height: 1)
                draggingItem.imageComponentsProvider = { [hiddenComponent] }
            }
            return draggingItem
        }
    }

    private static func makeRenderedIconImage(from source: NSImage, side: CGFloat) -> NSImage {
        let size = NSSize(width: side, height: side)
        return NSImage(size: size, flipped: false) { rect in
            source.draw(
                in: rect,
                from: .zero,
                operation: .sourceOver,
                fraction: 1.0,
                respectFlipped: true,
                hints: [.interpolation: NSImageInterpolation.high]
            )
            return true
        }
    }

    private static func makeCountBadgeImage(count: Int) -> (image: NSImage, size: NSSize) {
        let label = "\(count)" as NSString
        let font = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .bold)
        let attrs: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: NSColor.white,
        ]
        let textSize = label.size(withAttributes: attrs)
        let height: CGFloat = 20
        let width = max(height, ceil(textSize.width) + 11)
        let size = NSSize(width: width, height: height)

        let image = NSImage(size: size, flipped: false) { rect in
            let pillRect = rect.insetBy(dx: 1, dy: 1)
            let pill = NSBezierPath(roundedRect: pillRect, xRadius: pillRect.height / 2, yRadius: pillRect.height / 2)
            NSColor.controlAccentColor.setFill()
            pill.fill()
            NSColor.white.withAlphaComponent(0.92).setStroke()
            pill.lineWidth = 1.25
            pill.stroke()

            let textOrigin = NSPoint(
                x: (rect.width - textSize.width) / 2,
                y: (rect.height - textSize.height) / 2
            )
            label.draw(at: textOrigin, withAttributes: attrs)
            return true
        }
        return (image, size)
    }

    private static func transparentPlaceholderImage() -> NSImage {
        NSImage(size: NSSize(width: 1, height: 1), flipped: false) { _ in true }
    }
}

// MARK: - Non-Intrusive AppKit NSDraggingSource & Window Event Tracker

@MainActor
final class FileDragSourceNSView: NSView, NSDraggingSource {
    var isEnabled = true
    var resolveURLs: (() -> [URL])?
    var onDropSucceeded: (() -> Void)?

    private weak var trackedPanel: NSWindow?
    private var isPanelFaded = false

    override var mouseDownCanMoveWindow: Bool { false }

    /// Pass all normal clicks, double-clicks, Cmd/Shift multi-select clicks, buttons,
    /// right-click context menus, hover tracking, and scroll wheel events cleanly through.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil {
            FileDragEventTracker.shared.register(self)
        } else {
            FileDragEventTracker.shared.unregister(self)
        }
    }

    @discardableResult
    func startDraggingSession(with urls: [URL], event: NSEvent) -> NSDraggingSession? {
        guard let hostWindow = window, !urls.isEmpty else { return nil }
        let anchor = convert(event.locationInWindow, from: nil)
        let items = FileDragSession.makeDraggingItems(for: urls, anchor: anchor)
        guard !items.isEmpty else { return nil }

        trackedPanel = hostWindow
        isPanelFaded = false

        let session = beginDraggingSession(with: items, event: event, source: self)
        session.animatesToStartingPositionsOnCancelOrFail = true
        session.draggingFormation = .none
        let pbItemsCount = session.draggingPasteboard.pasteboardItems?.count ?? -1
        let pbFilenamesCount = (session.draggingPasteboard.propertyList(
            forType: NSPasteboard.PasteboardType("NSFilenamesPboardType")
        ) as? [Any])?.count ?? -1
        FileDragSession.logger.notice(
            "startDraggingSession urls=\(urls.count, privacy: .public) items=\(items.count, privacy: .public) pbItems=\(pbItemsCount, privacy: .public) pbFilenames=\(pbFilenamesCount, privacy: .public)"
        )
        return session
    }

    func draggingSession(
        _ session: NSDraggingSession,
        sourceOperationMaskFor context: NSDraggingContext
    ) -> NSDragOperation {
        switch context {
        case .outsideApplication:
            return [.copy, .link, .generic]
        case .withinApplication:
            return [.copy, .generic]
        @unknown default:
            return [.copy, .generic]
        }
    }

    func draggingSession(_ session: NSDraggingSession, movedTo screenPoint: NSPoint) {
        guard let panel = trackedPanel ?? window else { return }
        let shouldFade = FileDragSession.shouldFadePanel(screenPoint: screenPoint, panelFrame: panel.frame)
        guard shouldFade != isPanelFaded else { return }
        isPanelFaded = shouldFade
        let targetAlpha: CGFloat = shouldFade ? FileDragSession.panelFadeAlpha : 1.0
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0.14
            panel.animator().alphaValue = targetAlpha
        }
    }

    func draggingSession(
        _ session: NSDraggingSession,
        endedAt screenPoint: NSPoint,
        operation: NSDragOperation
    ) {
        let panel = trackedPanel ?? window
        trackedPanel = nil
        isPanelFaded = false
        if let panel {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = 0
                panel.animator().alphaValue = 1.0
            }
            panel.alphaValue = 1.0
        }
        FileDragSession.logger.notice(
            "draggingSession ended operation=\(operation.rawValue, privacy: .public) dismiss=\(FileDragSession.shouldDismissAfterDrag(operation: operation), privacy: .public)"
        )
        if FileDragSession.shouldDismissAfterDrag(operation: operation) {
            onDropSucceeded?()
        }
    }
}

@MainActor
final class FileDragEventTracker {
    static let shared = FileDragEventTracker()

    private struct ActivePress {
        weak var view: FileDragSourceNSView?
        let downPointInWindow: NSPoint
        let eventNumber: Int
    }

    private let registeredViews = NSHashTable<FileDragSourceNSView>.weakObjects()
    private var mouseDownMonitor: Any?
    private var activeTrackingMonitor: Any?
    private var activePress: ActivePress?
    private var suppressedDragEventNumber: Int?
    private var dragSessionDidStart = false
    private weak var lastHandledEvent: NSEvent?

    private init() {}

    func register(_ view: FileDragSourceNSView) {
        registeredViews.add(view)
        installMouseDownMonitorIfNeeded()
    }

    func unregister(_ view: FileDragSourceNSView) {
        registeredViews.remove(view)
        if activePress?.view === view {
            activePress = nil
            removeActiveTrackingMonitor()
        }
    }

    /// Direct window hook (called from `SearchPanel.sendEvent` and testable in-process without CGS event tap).
    @discardableResult
    func handleWindowEvent(_ event: NSEvent, in window: NSWindow) -> Bool {
        if lastHandledEvent === event {
            return shouldConsumeAlreadyHandled(event)
        }
        lastHandledEvent = event
        return process(event, explicitWindow: window)
    }

    private func installMouseDownMonitorIfNeeded() {
        guard mouseDownMonitor == nil else { return }
        mouseDownMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown]) { [weak self] event in
            guard let self else { return event }
            if self.lastHandledEvent !== event {
                self.lastHandledEvent = event
                _ = self.process(event, explicitWindow: event.window)
            }
            return event
        }
    }

    private func installActiveTrackingMonitorIfNeeded() {
        guard activeTrackingMonitor == nil else { return }
        activeTrackingMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDragged, .leftMouseUp]) { [weak self] event in
            guard let self else { return event }
            let consume: Bool
            if self.lastHandledEvent === event {
                consume = self.shouldConsumeAlreadyHandled(event)
            } else {
                self.lastHandledEvent = event
                consume = self.process(event, explicitWindow: event.window)
            }
            return consume ? nil : event
        }
    }

    private func removeActiveTrackingMonitor() {
        if let monitor = activeTrackingMonitor {
            NSEvent.removeMonitor(monitor)
            activeTrackingMonitor = nil
        }
    }

    private func shouldConsumeAlreadyHandled(_ event: NSEvent) -> Bool {
        switch event.type {
        case .leftMouseDragged, .leftMouseUp:
            return dragSessionDidStart && suppressedDragEventNumber == event.eventNumber
        default:
            return false
        }
    }

    private func process(_ event: NSEvent, explicitWindow: NSWindow?) -> Bool {
        switch event.type {
        case .leftMouseDown:
            activePress = nil
            suppressedDragEventNumber = nil
            dragSessionDidStart = false
            removeActiveTrackingMonitor()

            guard event.clickCount == 1,
                  event.modifierFlags.intersection([.control, .command, .shift]).isEmpty,
                  let window = explicitWindow ?? event.window else {
                return false
            }

            let pointInWindow = event.locationInWindow
            if let hitView = window.contentView?.hitTest(pointInWindow),
               hitView is NSControl || hitView is NSScroller {
                return false
            }

            guard let matched = deepestMatchingSourceView(at: pointInWindow, in: window) else {
                return false
            }

            activePress = ActivePress(
                view: matched,
                downPointInWindow: pointInWindow,
                eventNumber: event.eventNumber
            )
            installActiveTrackingMonitorIfNeeded()
            return false

        case .leftMouseDragged:
            if suppressedDragEventNumber == event.eventNumber {
                return dragSessionDidStart
            }
            guard let press = activePress,
                  let sourceView = press.view,
                  let window = explicitWindow ?? event.window,
                  sourceView.window === window,
                  sourceView.isEnabled,
                  !sourceView.isHiddenOrHasHiddenAncestor else {
                activePress = nil
                removeActiveTrackingMonitor()
                return false
            }

            let dx = event.locationInWindow.x - press.downPointInWindow.x
            let dy = event.locationInWindow.y - press.downPointInWindow.y
            guard hypot(dx, dy) >= FileDragSession.minimumDragDistance else {
                return false
            }

            activePress = nil
            suppressedDragEventNumber = press.eventNumber
            let urls = sourceView.resolveURLs?() ?? []
            guard !urls.isEmpty else {
                dragSessionDidStart = false
                removeActiveTrackingMonitor()
                return false
            }

            dragSessionDidStart = true
            removeActiveTrackingMonitor()
            _ = sourceView.startDraggingSession(with: urls, event: event)
            return true

        case .leftMouseUp:
            activePress = nil
            removeActiveTrackingMonitor()
            if suppressedDragEventNumber == event.eventNumber {
                let consume = dragSessionDidStart
                suppressedDragEventNumber = nil
                dragSessionDidStart = false
                return consume
            }
            return false

        default:
            return false
        }
    }

    func deepestMatchingSourceView(at pointInWindow: NSPoint, in window: NSWindow) -> FileDragSourceNSView? {
        var best: FileDragSourceNSView?
        var bestDepth = -1
        for candidate in registeredViews.allObjects {
            guard candidate.window === window,
                  candidate.isEnabled,
                  !candidate.isHiddenOrHasHiddenAncestor else { continue }
            let local = candidate.convert(pointInWindow, from: nil)
            // On macOS 14+, SwiftUI NSViews default to `clipsToBounds = false`, so `visibleRect`
            // expands to the entire ScrollView viewport instead of this row's frame. Intersecting
            // with `bounds` guarantees we only match the exact visible portion of this row.
            let hitRect = candidate.bounds.intersection(candidate.visibleRect)
            guard !hitRect.isEmpty, hitRect.contains(local) else { continue }
            let depth = viewDepth(of: candidate)
            if depth >= bestDepth {
                bestDepth = depth
                best = candidate
            }
        }
        return best
    }

    private func viewDepth(of view: NSView) -> Int {
        var depth = 0
        var cursor = view.superview
        while let parent = cursor {
            depth += 1
            cursor = parent.superview
        }
        return depth
    }
}

@MainActor
struct FileDragGestureOverlay: NSViewRepresentable {
    var isEnabled: Bool = true
    let resolveURLs: () -> [URL]
    var onDropSucceeded: () -> Void = {}

    func makeNSView(context: Context) -> FileDragSourceNSView {
        let view = FileDragSourceNSView()
        view.isEnabled = isEnabled
        view.resolveURLs = resolveURLs
        view.onDropSucceeded = onDropSucceeded
        return view
    }

    func updateNSView(_ nsView: FileDragSourceNSView, context: Context) {
        nsView.isEnabled = isEnabled
        nsView.resolveURLs = resolveURLs
        nsView.onDropSucceeded = onDropSucceeded
    }
}

extension View {
    func fileDragSource(
        isEnabled: Bool = true,
        resolveURLs: @escaping () -> [URL],
        onDropSucceeded: @escaping () -> Void = {}
    ) -> some View {
        background(
            FileDragGestureOverlay(
                isEnabled: isEnabled,
                resolveURLs: resolveURLs,
                onDropSucceeded: onDropSucceeded
            )
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        )
    }
}
