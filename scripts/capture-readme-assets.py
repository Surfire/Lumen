#!/usr/bin/env python3
"""Capture genuine offscreen Lumen.app screenshots against a synthetic corpus and frame README / OG assets."""

import argparse
import base64
import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


CAPTURE_SWIFT_MAIN = r'''
import AppKit
import Foundation
import WebKit

struct CaptureScenario: Decodable {
    let name: String
    let outputPath: String
    let language: String
    let appearance: String
    let scopeFolderName: String?
    let query: String
    let selectFileName: String
    let minimumHits: Int
    let expectKind: String
    let expectPdfPage: Int?
    let expectActiveSheet: Int?
    let expectMarkdownImageCount: Int?
}

struct CaptureManifest: Decodable {
    let scenarios: [CaptureScenario]
}

struct CaptureReportEntry: Encodable {
    let name: String
    let outputPath: String
    let width: Int
    let height: Int
    let hitCount: Int
    let hitNames: [String]
    let displayedPaths: [String]
    let selectedName: String
    let selectedPdfPage: Int?
    let scopedBreadcrumbs: [String]
}

enum CaptureError: Error, CustomStringConvertible {
    case message(String)
    var description: String {
        switch self {
        case .message(let text): return text
        }
    }
}

@MainActor
final class CaptureRunner {
    private let manifest: CaptureManifest

    init(manifest: CaptureManifest) {
        self.manifest = manifest
    }

    private func until(_ label: String, timeoutSeconds: Double = 15, condition: @escaping () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(timeoutSeconds)
        while ContinuousClock.now < deadline {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(25))
        }
        throw CaptureError.message("Timed out waiting for: \(label)")
    }

    private func waitJS<T>(_ container: DocumentWebPreviewContainer, label: String, evaluate: @escaping () async -> T?) async throws -> T {
        let deadline = ContinuousClock.now + .seconds(15)
        while ContinuousClock.now < deadline {
            if let val = await evaluate() { return val }
            try await Task.sleep(for: .milliseconds(35))
        }
        throw CaptureError.message("Timed out waiting for WebKit JS: \(label)")
    }

    private func editor(in app: AppDelegate) throws -> NSTextView {
        if let current = app.searchField.currentEditor() as? NSTextView {
            return current
        }
        app.panel.makeFirstResponder(app.searchField)
        if let current = app.searchField.currentEditor() as? NSTextView {
            return current
        }
        throw CaptureError.message("Missing search field editor")
    }

    private func type(_ text: String, into app: AppDelegate) throws {
        let fieldEditor = try editor(in: app)
        fieldEditor.unmarkText()
        fieldEditor.string = text
        fieldEditor.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
        app.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: app.searchField))
    }

    private func pressTab(in app: AppDelegate) throws {
        let fieldEditor = try editor(in: app)
        _ = app.control(app.searchField, textView: fieldEditor, doCommandBy: #selector(NSResponder.insertTab(_:)))
    }

    private func openInlinePreview(in app: AppDelegate) throws {
        guard case .file(let hit) = app.model.selectedResult else {
            throw CaptureError.message("No file selected before preview")
        }
        app.panel.browsing = true
        if !app.inlinePreview.isOpen {
            app.panel.onFileAction?(.preview)
        } else if app.inlinePreview.hit != hit {
            app.panel.onFileAction?(.preview)
            app.panel.onFileAction?(.preview)
        }
    }

    private func renderPanelBitmap(_ app: AppDelegate, appearanceName: NSAppearance.Name) async throws -> (Data, Int, Int) {
        guard let surface = app.panel.contentView,
              let appearance = NSAppearance(named: appearanceName) else {
            throw CaptureError.message("Cannot configure panel appearance")
        }
        app.panel.appearance = appearance
        NSApp.appearance = appearance
        surface.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(80))
        surface.layoutSubtreeIfNeeded()

        let bounds = surface.bounds
        let nativeRep = surface.bitmapImageRepForCachingDisplay(in: bounds)
        let scale: CGFloat = {
            if let nativeRep, bounds.width > 0 {
                return max(2.0, CGFloat(nativeRep.pixelsWide) / bounds.width)
            }
            return 2.0
        }()
        let pxW = Int((bounds.width * scale).rounded())
        let pxH = Int((bounds.height * scale).rounded())

        guard let cacheRep = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: pxW, pixelsHigh: pxH,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ) else {
            throw CaptureError.message("Failed to allocate panel bitmap")
        }
        cacheRep.size = bounds.size
        appearance.performAsCurrentDrawingAppearance {
            surface.cacheDisplay(in: bounds, to: cacheRep)
        }

        let webSnap: (NSImage, NSRect)?
        if let container = app.inlinePreview.activeWebContainer,
           let snapshot = await container.captureSnapshot() {
            let rectInSurface = container.convert(container.bounds, to: surface)
            webSnap = (snapshot, rectInSurface)
        } else {
            webSnap = nil
        }

        guard let outRep = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: pxW, pixelsHigh: pxH,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ) else {
            throw CaptureError.message("Failed to allocate composite bitmap")
        }
        outRep.size = bounds.size

        NSGraphicsContext.saveGraphicsState()
        guard let ctx = NSGraphicsContext(bitmapImageRep: outRep) else {
            throw CaptureError.message("Failed to create graphics context")
        }
        NSGraphicsContext.current = ctx
        NSBezierPath(roundedRect: bounds, xRadius: SearchBackdrop.cornerRadius, yRadius: SearchBackdrop.cornerRadius).addClip()
        cacheRep.draw(in: bounds)
        if let (webImage, rectInSurface) = webSnap {
            NSGraphicsContext.saveGraphicsState()
            NSBezierPath(roundedRect: rectInSurface, xRadius: 8, yRadius: 8).addClip()
            webImage.draw(in: rectInSurface, from: .zero, operation: .sourceOver, fraction: 1.0)
            NSGraphicsContext.restoreGraphicsState()
        }
        NSGraphicsContext.restoreGraphicsState()

        guard let png = outRep.representation(using: .png, properties: [:]) else {
            throw CaptureError.message("Failed to encode PNG")
        }
        return (png, outRep.pixelsWide, outRep.pixelsHigh)
    }

    func run(app: AppDelegate) async {
        do {
            app.model.setContentPaused(true)
            app.model.pauseEmbeddings()
            try await until("index ready") {
                app.model.indexPhase == .ready && app.model.canSearch
            }

            app.showSearch()
            app.panel.contentView?.layoutSubtreeIfNeeded()

            var reports: [CaptureReportEntry] = []

            for scenario in manifest.scenarios {
                if app.inlinePreview.isOpen {
                    _ = app.inlinePreview.close()
                }
                app.model.clearDirectoryScope()
                if app.model.language != scenario.language {
                    app.model.language = scenario.language
                    try await Task.sleep(for: .milliseconds(80))
                }
                let appearanceName: NSAppearance.Name = scenario.appearance == "dark" ? .darkAqua : .aqua
                app.panel.appearance = NSAppearance(named: appearanceName)
                NSApp.appearance = NSAppearance(named: appearanceName)

                if let scopeFolderName = scenario.scopeFolderName {
                    try type(scopeFolderName, into: app)
                    try await until("scope folder \(scopeFolderName) found") {
                        !app.model.searching && app.model.hits.contains {
                            $0.kind == "directory" && $0.name == scopeFolderName
                        }
                    }
                    guard let folderHit = app.model.hits.first(where: { $0.kind == "directory" && $0.name == scopeFolderName }) else {
                        throw CaptureError.message("Missing folder hit \(scopeFolderName)")
                    }
                    app.model.set(\.selectedID, to: folderHit.id)
                    app.panel.browsing = true
                    try pressTab(in: app)
                    try await until("directory scope entered") {
                        app.model.activeScopeBreadcrumbs.last == scopeFolderName
                    }
                }

                try type(scenario.query, into: app)
                try await until("hits for \(scenario.name)") {
                    !app.model.searching &&
                    app.model.hits.count >= scenario.minimumHits &&
                    app.model.hits.contains { $0.name == scenario.selectFileName }
                }

                guard let targetHit = app.model.hits.first(where: { $0.name == scenario.selectFileName }) else {
                    throw CaptureError.message("Missing target file \(scenario.selectFileName)")
                }
                if let expectedPage = scenario.expectPdfPage {
                    try await until("pdf page \(expectedPage) populated") {
                        app.model.hits.first(where: { $0.name == scenario.selectFileName })?.pdf_page == expectedPage
                    }
                }

                guard let finalHit = app.model.hits.first(where: { $0.name == scenario.selectFileName }) else {
                    throw CaptureError.message("Lost target file \(scenario.selectFileName)")
                }
                app.model.set(\.selectedID, to: finalHit.id)
                try openInlinePreview(in: app)

                if scenario.expectKind == "pdf" {
                    let expectedPage = scenario.expectPdfPage ?? 1
                    try await until("inline PDF ready for \(scenario.name)") {
                        if case .ready(_, let doc) = app.inlinePreview.state,
                           case .pdf(_, let page, _) = doc.visual {
                            return page == expectedPage && app.inlinePreview.image != nil
                        }
                        return false
                    }
                } else {
                    try await until("inline WebKit container ready for \(scenario.name)") {
                        if case .ready(_, let doc) = app.inlinePreview.state {
                            return doc.richHTML != nil && app.inlinePreview.activeWebContainer != nil
                        }
                        return false
                    }
                    guard let container = app.inlinePreview.activeWebContainer else {
                        throw CaptureError.message("Missing WebKit container")
                    }
                    let wantDark = scenario.appearance == "dark"
                    let expectedSheet = scenario.expectActiveSheet
                    let minImgs = scenario.expectMarkdownImageCount ?? 0
                    _ = try await waitJS(container, label: scenario.name) {
                        await container.evaluateVerificationJS("""
                        (() => {
                          const p = window.__lumenPreview;
                          if (!p) return null;
                          const dark = window.matchMedia('(prefers-color-scheme: dark)').matches;
                          if (dark !== \(wantDark ? "true" : "false")) return null;
                          const expectedSheet = \(expectedSheet.map(String.init) ?? "null");
                          if (expectedSheet !== null) {
                            const activeIdx = typeof p.activeSheetIndex === 'number' ? p.activeSheetIndex : p.activeSheet;
                            if (activeIdx !== expectedSheet) return null;
                            const panel = document.querySelector(`.lumen-sheet-panel[data-sheet-idx="${expectedSheet}"]`);
                            if (!panel || getComputedStyle(panel).display === 'none') return null;
                          }
                          const minImgs = \(minImgs);
                          if (minImgs > 0) {
                            const imgs = Array.from(document.querySelectorAll('img'));
                            const loaded = imgs.filter(i => i.complete && i.naturalWidth > 0);
                            if (loaded.length < minImgs) return null;
                          }
                          return true;
                        })()
                        """) as? Bool
                    }
                    try await Task.sleep(for: .milliseconds(120))
                }

                let (pngData, pxW, pxH) = try await renderPanelBitmap(app, appearanceName: appearanceName)
                let outURL = URL(fileURLWithPath: scenario.outputPath)
                try FileManager.default.createDirectory(at: outURL.deletingLastPathComponent(), withIntermediateDirectories: true)
                try pngData.write(to: outURL)

                let displayedPaths = app.model.hits.prefix(8).map { hit -> String in
                    let parent = URL(fileURLWithPath: hit.path).deletingLastPathComponent().path
                    return (parent as NSString).abbreviatingWithTildeInPath
                }
                for path in displayedPaths {
                    if path.hasPrefix("/tmp/") || path.hasPrefix("/private/") || path.hasPrefix("/var/") {
                        throw CaptureError.message("Non-tilde path leaked in \(scenario.name): \(path)")
                    }
                }
                reports.append(CaptureReportEntry(
                    name: scenario.name,
                    outputPath: scenario.outputPath,
                    width: pxW,
                    height: pxH,
                    hitCount: app.model.hits.count,
                    hitNames: Array(app.model.hits.prefix(8).map(\.name)),
                    displayedPaths: displayedPaths,
                    selectedName: targetHit.name,
                    selectedPdfPage: finalHit.pdf_page,
                    scopedBreadcrumbs: app.model.activeScopeBreadcrumbs
                ))
            }

            let reportJSON = try JSONEncoder().encode(reports)
            if let text = String(data: reportJSON, encoding: .utf8) {
                print("CAPTURE_REPORT:\(text)")
            }
            app.model.close()
            app.globalHotKey.close()
            NSApp.terminate(nil)
        } catch {
            fputs("Demo capture failed: \(error)\n", stderr)
            app.model.close()
            app.globalHotKey.close()
            exit(1)
        }
    }
}

@main
struct DemoCaptureMain {
    @MainActor static func main() {
        let args = CommandLine.arguments
        guard args.count == 2 else {
            fputs("Usage: LumenDemoCapture <manifest.json>\n", stderr)
            exit(2)
        }
        do {
            let data = try Data(contentsOf: URL(fileURLWithPath: args[1]))
            let manifest = try JSONDecoder().decode(CaptureManifest.self, from: data)
            let defaults = UserDefaults.standard
            defaults.set(true, forKey: "launcher.shortcutDisabled")
            defaults.set(false, forKey: "autoCheckUpdates")
            defaults.set(true, forKey: "contentIndexingPaused")
            defaults.set(true, forKey: "gemmaIndexingPaused")

            let application = NSApplication.shared
            let launcher = AppDelegate()
            let runner = CaptureRunner(manifest: manifest)
            application.delegate = launcher
            application.setActivationPolicy(.prohibited)
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(80)) {
                Task { @MainActor in
                    await runner.run(app: launcher)
                }
            }
            withExtendedLifetime((launcher, runner)) {
                application.run()
            }
        } catch {
            fputs("Startup error: \(error)\n", stderr)
            exit(1)
        }
    }
}
'''


SWIFT_HTML_RENDERER = r'''
import AppKit
import Foundation
import WebKit

struct RenderJob: Decodable {
    let htmlPath: String
    let outputPath: String
    let width: Int
    let height: Int
}

struct RenderBatch: Decodable {
    let jobs: [RenderJob]
}

@MainActor
final class CardRenderer: NSObject, WKNavigationDelegate {
    private let jobs: [RenderJob]
    private var idx = 0
    private var window: NSWindow?
    private var webView: WKWebView?

    init(jobs: [RenderJob]) {
        self.jobs = jobs
        super.init()
    }

    func start() {
        runNext()
    }

    private func runNext() {
        guard idx < jobs.count else {
            NSApp.terminate(nil)
            return
        }
        let job = jobs[idx]
        let rect = NSRect(x: 0, y: 0, width: job.width, height: job.height)
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = true

        let wv = WKWebView(frame: rect, configuration: config)
        wv.navigationDelegate = self
        wv.setValue(false, forKey: "drawsBackground")

        let win = NSWindow(
            contentRect: rect,
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        win.isOpaque = false
        win.backgroundColor = .clear
        win.contentView = wv
        self.window = win
        self.webView = wv

        let url = URL(fileURLWithPath: job.htmlPath)
        wv.loadFileURL(url, allowingReadAccessTo: url.deletingLastPathComponent())
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        let job = jobs[idx]
        _ = Task { @MainActor in
            _ = try? await webView.evaluateJavaScript("""
            (async () => {
              await document.fonts.ready;
              const imgs = Array.from(document.querySelectorAll('img'));
              await Promise.all(imgs.map(img => img.complete ? Promise.resolve() : new Promise(r => {
                img.addEventListener('load', r, { once: true });
                img.addEventListener('error', r, { once: true });
              })));
              return true;
            })()
            """)
            try? await Task.sleep(for: .milliseconds(90))
            let cfg = WKSnapshotConfiguration()
            cfg.rect = CGRect(x: 0, y: 0, width: job.width, height: job.height)
            cfg.snapshotWidth = NSNumber(value: job.width)
            guard let snap = try? await webView.takeSnapshot(configuration: cfg),
                  let cgImage = snap.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
                fputs("Failed snapshot for \(job.outputPath)\n", stderr)
                exit(1)
            }
            guard let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
                  let ctx = CGContext(
                      data: nil,
                      width: job.width,
                      height: job.height,
                      bitsPerComponent: 8,
                      bytesPerRow: 0,
                      space: colorSpace,
                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
                  ) else {
                fputs("Failed CGContext for \(job.outputPath)\n", stderr)
                exit(1)
            }
            ctx.interpolationQuality = .high
            ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: job.width, height: job.height))
            guard let rendered = ctx.makeImage(),
                  let rep = Optional(NSBitmapImageRep(cgImage: rendered)),
                  let png = rep.representation(using: .png, properties: [:]) else {
                fputs("Failed PNG encode for \(job.outputPath)\n", stderr)
                exit(1)
            }
            let outURL = URL(fileURLWithPath: job.outputPath)
            try FileManager.default.createDirectory(at: outURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try png.write(to: outURL)
            self.idx += 1
            self.runNext()
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        fputs("WebKit navigation failed: \(error)\n", stderr)
        exit(1)
    }
}

@main
struct CardRenderMain {
    @MainActor static func main() {
        let args = CommandLine.arguments
        guard args.count == 2 else {
            fputs("Usage: render-cards <batch.json>\n", stderr)
            exit(2)
        }
        do {
            let data = try Data(contentsOf: URL(fileURLWithPath: args[1]))
            let batch = try JSONDecoder().decode(RenderBatch.self, from: data)
            let app = NSApplication.shared
            app.setActivationPolicy(.prohibited)
            let renderer = CardRenderer(jobs: batch.jobs)
            DispatchQueue.main.async {
                renderer.start()
            }
            withExtendedLifetime(renderer) {
                app.run()
            }
        } catch {
            fputs("Render error: \(error)\n", stderr)
            exit(1)
        }
    }
}
'''


APP_SWIFT_FILES = [
    "app/LauncherUpdater.swift",
    "app/LauncherEngine.swift",
    "app/LauncherHotKey.swift",
    "app/LauncherModel.swift",
    "app/WindowAccess.swift",
    "app/WindowManagement.swift",
    "app/FileDialogBridge.swift",
    "app/SelectionContextBridge.swift",
    "app/LauncherViews.swift",
    "app/SettingsDesignSystem.swift",
    "app/LocalEmbeddingSettings.swift",
    "app/LauncherSettingsViews.swift",
    "app/LauncherHighlight.swift",
    "app/LauncherActions.swift",
    "app/LauncherSystemActions.swift",
    "app/LauncherFileQuery.swift",
    "app/LauncherPreview.swift",
    "app/LauncherShortcuts.swift",
    "app/SnippetLibrary.swift",
    "app/LauncherCalculation.swift",
    "app/LauncherCurrencyRates.swift",
    "app/LauncherBookmarks.swift",
    "app/LauncherPersonalData.swift",
    "app/LumenCommandCatalog.swift",
    "app/LumenQuickAnswer.swift",
    "app/LauncherCommands.swift",
    "app/LauncherScripts.swift",
    "app/LauncherImageSearch.swift",
    "app/ClipboardStore.swift",
    "app/ClipboardManager.swift",
    "app/ClipboardViews.swift",
    "app/InlinePreview.swift",
    "app/MacPreview.swift",
    "app/DocumentPreviewRenderer.swift",
    "app/DocumentWebPreviewView.swift",
    "app/MacInlinePreviewView.swift",
    "app/LauncherInlinePreview.swift",
    "app/TranslationClient.swift",
    "app/TranslationModel.swift",
    "app/TranslationPanel.swift",
    "app/LauncherExternalVolumes.swift",
    "app/GemmaAssetManager.swift",
]


def data_uri(path: Path) -> str:
    encoded = base64.b64encode(path.read_bytes()).decode("ascii")
    return f"data:image/png;base64,{encoded}"


def build_capture_app(repo_root: Path, work_dir: Path) -> Path:
    bundle = repo_root / "target/Lumen.app"
    if not (bundle / "Contents/Resources/lumen").is_file() or not (repo_root / "target/release/liblumen.a").is_file():
        raise SystemExit("Release Lumen.app not found. Run scripts/build-app.sh first.")

    lumen_app_src = (repo_root / "app/LumenApp.swift").read_text(encoding="utf-8")
    patched = lumen_app_src.replace("@main\nstruct LumenApp {", "struct LumenApp {", 1)
    patched = patched.replace(
        "        panel.alphaValue = 1\n        panel.makeKeyAndOrderFront(nil)",
        "        panel.alphaValue = 1\n        // offscreen capture omits makeKeyAndOrderFront",
    )
    patched = patched.replace(
        "            panel.alphaValue = 1\n            panel.makeKeyAndOrderFront(nil)",
        "            panel.alphaValue = 1\n            // offscreen capture omits makeKeyAndOrderFront",
    )
    if patched == lumen_app_src:
        raise RuntimeError("Failed to patch LumenApp.swift copy for offscreen capture")

    patched_app_swift = work_dir / "LumenAppCapture.swift"
    patched_app_swift.write_text(patched, encoding="utf-8")
    capture_main_swift = work_dir / "DemoCaptureMain.swift"
    capture_main_swift.write_text(CAPTURE_SWIFT_MAIN, encoding="utf-8")

    cap_app = work_dir / "LumenDemoCapture.app"
    (cap_app / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
    (cap_app / "Contents/Resources").mkdir(parents=True, exist_ok=True)

    for res_name in ("lumen", "LumenPdfExtractor", "LumenImageOcrExtractor", "gemma-assets.json"):
        src = bundle / "Contents/Resources" / res_name
        dst = cap_app / "Contents/Resources" / res_name
        if src.exists():
            shutil.copy2(src, dst)

    plist = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>LumenDemoCapture</string>
  <key>CFBundleIdentifier</key><string>io.github.surfire.lumen.demo-capture</string>
  <key>CFBundleName</key><string>Lumen</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.7.1</string>
  <key>CFBundleVersion</key><string>46</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
</dict></plist>
"""
    (cap_app / "Contents/Info.plist").write_text(plist, encoding="utf-8")

    arch = subprocess.check_output(["uname", "-m"], text=True).strip()
    swift_target = f"{arch}-apple-macosx14.0"
    swift_sources = [str(repo_root / rel) for rel in APP_SWIFT_FILES] + [
        str(patched_app_swift),
        str(capture_main_swift),
    ]
    cmd = [
        "/usr/bin/xcrun",
        "swiftc",
        "-O",
        "-swift-version",
        "5",
        "-target",
        swift_target,
        "-module-cache-path",
        str(repo_root / "target/SwiftModuleCache"),
        "-parse-as-library",
        "-import-objc-header",
        str(repo_root / "include/lumen_core.h"),
        str(repo_root / "target/release/liblumen.a"),
        "-larchive",
        "-Xlinker",
        "-dead_strip",
        "-Xlinker",
        "-dead_strip_dylibs",
        "-framework",
        "DiskArbitration",
        "-framework",
        "IOKit",
        "-framework",
        "WebKit",
        "-framework",
        "Contacts",
        "-framework",
        "EventKit",
        *swift_sources,
        "-o",
        str(cap_app / "Contents/MacOS/LumenDemoCapture"),
    ]
    subprocess.run(cmd, check=True, timeout=180)
    subprocess.run(["codesign", "--force", "--sign", "-", str(cap_app)], check=True, timeout=30)
    return cap_app


def build_html_renderer(work_dir: Path) -> Path:
    src = work_dir / "CardRenderMain.swift"
    bin_path = work_dir / "render-cards"
    src.write_text(SWIFT_HTML_RENDERER, encoding="utf-8")
    arch = subprocess.check_output(["uname", "-m"], text=True).strip()
    subprocess.run(
        [
            "/usr/bin/xcrun",
            "swiftc",
            "-O",
            "-swift-version",
            "5",
            "-target",
            f"{arch}-apple-macosx14.0",
            "-parse-as-library",
            "-framework",
            "AppKit",
            "-framework",
            "WebKit",
            str(src),
            "-o",
            str(bin_path),
        ],
        check=True,
        timeout=90,
    )
    return bin_path


def search_card_html(*, dark: bool, title: str, subtitle: str, badge: str, screenshot_uri: str) -> str:
    if dark:
        bg = """
        background:
          radial-gradient(960px 540px at 84% 12%, rgba(225, 29, 72, 0.22), transparent 62%),
          radial-gradient(880px 540px at 14% 88%, rgba(56, 189, 248, 0.14), transparent 65%),
          linear-gradient(145deg, #070B14 0%, #0D1426 54%, #10172A 100%);
        """
        title_color = "#F8FAFC"
        sub_color = "#94A3B8"
        pill_style = "background: rgba(15, 23, 42, 0.72); border: 1px solid rgba(248, 250, 252, 0.16); color: #E2E8F0;"
        shot_shadow = "0 36px 90px rgba(0, 0, 0, 0.65), 0 0 0 1px rgba(255, 255, 255, 0.08)"
    else:
        bg = """
        background:
          radial-gradient(980px 560px at 85% 10%, rgba(251, 113, 133, 0.24), transparent 60%),
          radial-gradient(860px 520px at 12% 88%, rgba(56, 189, 248, 0.12), transparent 62%),
          linear-gradient(145deg, #FBF8F5 0%, #F4ECE6 52%, #EFE5DE 100%);
        """
        title_color = "#0F172A"
        sub_color = "#475569"
        pill_style = "background: rgba(255, 255, 255, 0.85); border: 1px solid rgba(15, 23, 42, 0.11); color: #1E293B; box-shadow: 0 8px 24px rgba(15,23,42,0.06);"
        shot_shadow = "0 32px 84px rgba(15, 23, 42, 0.22), 0 0 0 1px rgba(15, 23, 42, 0.08)"

    return f"""<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  html, body {{
    width: 2200px; height: 1320px; overflow: hidden;
    font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "SF Pro Display", sans-serif;
    -webkit-font-smoothing: antialiased;
  }}
  body {{
    {bg}
    position: relative;
    padding: 58px 84px 56px;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
  }}
  .grid-overlay {{
    position: absolute; inset: 0; pointer-events: none;
    background-image:
      linear-gradient(to right, rgba(148,163,184,0.04) 1px, transparent 1px),
      linear-gradient(to bottom, rgba(148,163,184,0.04) 1px, transparent 1px);
    background-size: 56px 56px;
  }}
  .header {{
    position: relative; z-index: 2;
    display: flex; align-items: flex-start; justify-content: space-between; gap: 36px;
  }}
  .title {{
    font-size: 43px; font-weight: 760; letter-spacing: -0.02em;
    color: {title_color}; line-height: 1.22;
  }}
  .subtitle {{
    margin-top: 10px;
    font-size: 22px; font-weight: 500; color: {sub_color};
    line-height: 1.4;
  }}
  .pill {{
    flex-shrink: 0;
    padding: 14px 26px;
    border-radius: 999px;
    font-size: 20px; font-weight: 600;
    white-space: nowrap;
    margin-top: 6px;
    {pill_style}
  }}
  .stage {{
    position: relative; z-index: 2;
    flex: 1;
    display: flex; align-items: center; justify-content: center;
    padding-top: 18px;
  }}
  .capture-wrap {{
    border-radius: 34px;
    overflow: hidden;
    box-shadow: {shot_shadow};
    display: inline-flex;
  }}
  .capture-wrap img {{
    display: block;
    width: auto;
    height: auto;
    max-width: 1920px;
    max-height: 1040px;
  }}
</style>
</head>
<body>
  <div class="grid-overlay"></div>
  <header class="header">
    <div>
      <h1 class="title">{title}</h1>
      <p class="subtitle">{subtitle}</p>
    </div>
    <div class="pill">{badge}</div>
  </header>
  <main class="stage">
    <div class="capture-wrap">
      <img src="{screenshot_uri}" alt="Lumen Capture">
    </div>
  </main>
</body>
</html>
"""


def hero_html(
    *,
    lang_badge: str,
    headline_line1: str,
    headline_line2: str,
    subtitle: str,
    pills: list[tuple[str, str]],
    caption: str,
    logo_uri: str,
    screenshot_uri: str,
) -> str:
    pills_html = "".join(
        f'<div class="feature-pill"><span class="ico">{ico}</span><span>{label}</span></div>'
        for ico, label in pills
    )
    return f"""<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  html, body {{
    width: 2400px; height: 860px; overflow: hidden;
    font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "SF Pro Display", sans-serif;
    -webkit-font-smoothing: antialiased;
  }}
  body {{
    background:
      radial-gradient(960px 640px at 78% 45%, rgba(225, 29, 72, 0.22), transparent 64%),
      radial-gradient(760px 520px at 18% 82%, rgba(56, 189, 248, 0.14), transparent 62%),
      linear-gradient(135deg, #070B14 0%, #0B1020 55%, #111827 100%);
    position: relative;
    padding: 52px 72px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 54px;
  }}
  .grid-overlay {{
    position: absolute; inset: 0; pointer-events: none;
    background-image:
      linear-gradient(to right, rgba(148,163,184,0.045) 1px, transparent 1px),
      linear-gradient(to bottom, rgba(148,163,184,0.045) 1px, transparent 1px);
    background-size: 56px 56px;
  }}
  .left {{
    position: relative; z-index: 2;
    width: 930px;
    flex-shrink: 0;
  }}
  .top-pill {{
    display: inline-flex; align-items: center; gap: 14px;
    padding: 10px 22px 10px 14px;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.72);
    border: 1px solid rgba(148, 163, 184, 0.25);
    color: #E2E8F0;
    font-size: 21px; font-weight: 550;
  }}
  .top-pill img {{
    width: 30px; height: 30px; border-radius: 7px; display: block;
  }}
  h1 {{
    margin-top: 32px;
    font-size: 72px; font-weight: 800; line-height: 1.15; letter-spacing: -0.025em;
    color: #F8FAFC;
  }}
  h1 .accent {{
    color: #FB7185;
    display: block;
    margin-top: 6px;
  }}
  .sub {{
    margin-top: 24px;
    font-size: 25px; line-height: 1.52; color: #94A3B8; font-weight: 450;
    max-width: 860px;
  }}
  .pills {{
    margin-top: 34px;
    display: flex; flex-wrap: wrap; gap: 14px;
  }}
  .feature-pill {{
    display: inline-flex; align-items: center; gap: 12px;
    padding: 15px 24px;
    border-radius: 14px;
    background: rgba(15, 23, 42, 0.68);
    border: 1px solid rgba(148, 163, 184, 0.24);
    color: #E2E8F0;
    font-size: 21px; font-weight: 600;
  }}
  .right {{
    position: relative; z-index: 2;
    flex: 1;
    display: flex; flex-direction: column; align-items: flex-end; justify-content: center;
  }}
  .capture-wrap {{
    border-radius: 23px;
    overflow: hidden;
    box-shadow: 0 32px 88px rgba(0, 0, 0, 0.72), 0 0 0 1px rgba(255, 255, 255, 0.10);
    display: inline-flex;
  }}
  .capture-wrap img {{
    display: block;
    width: auto;
    height: auto;
    max-width: 1248px;
    max-height: 730px;
  }}
  .caption {{
    margin-top: 14px;
    font-size: 18px;
    font-weight: 500;
    color: #94A3B8;
    letter-spacing: 0.01em;
  }}
</style>
</head>
<body>
  <div class="grid-overlay"></div>
  <section class="left">
    <div class="top-pill">
      <img src="{logo_uri}" alt="Lumen">
      <span>{lang_badge}</span>
    </div>
    <h1>{headline_line1}<span class="accent">{headline_line2}</span></h1>
    <p class="sub">{subtitle}</p>
    <div class="pills">{pills_html}</div>
  </section>
  <section class="right">
    <div class="capture-wrap">
      <img src="{screenshot_uri}" alt="Lumen.app">
    </div>
    <p class="caption">{caption}</p>
  </section>
</body>
</html>
"""


def social_preview_html(*, logo_uri: str, screenshot_uri: str) -> str:
    return f"""<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  html, body {{
    width: 1280px; height: 640px; overflow: hidden;
    font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", sans-serif;
    -webkit-font-smoothing: antialiased;
  }}
  body {{
    background:
      radial-gradient(560px 420px at 80% 42%, rgba(225, 29, 72, 0.24), transparent 65%),
      radial-gradient(460px 360px at 14% 86%, rgba(56, 189, 248, 0.16), transparent 64%),
      linear-gradient(135deg, #070B14 0%, #0B1020 56%, #111827 100%);
    position: relative;
    padding: 64px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 38px;
  }}
  .grid-overlay {{
    position: absolute; inset: 0; pointer-events: none;
    background-image:
      linear-gradient(to right, rgba(148,163,184,0.05) 1px, transparent 1px),
      linear-gradient(to bottom, rgba(148,163,184,0.05) 1px, transparent 1px);
    background-size: 40px 40px;
  }}
  .left {{
    position: relative; z-index: 2;
    width: 530px;
    flex-shrink: 0;
  }}
  .brand-row {{
    display: flex; align-items: center; gap: 14px;
  }}
  .brand-row img {{
    width: 56px; height: 56px; border-radius: 14px;
    box-shadow: 0 8px 24px rgba(0,0,0,0.45);
  }}
  .wordmark {{
    font-size: 40px; font-weight: 800; letter-spacing: -0.025em; color: #F8FAFC;
  }}
  .os-tags {{
    display: inline-flex; align-items: center; gap: 8px;
  }}
  .os-tag {{
    padding: 5px 13px; border-radius: 999px;
    background: rgba(225, 29, 72, 0.16);
    border: 1px solid rgba(251, 113, 133, 0.45);
    color: #FDA4AF; font-size: 13.5px; font-weight: 700; letter-spacing: 0.02em;
  }}
  .os-tag-win {{
    background: rgba(56, 189, 248, 0.14);
    border: 1px solid rgba(56, 189, 248, 0.45);
    color: #7DD3FC;
  }}
  .tagline {{
    margin-top: 26px;
    font-size: 32px; font-weight: 780; line-height: 1.24; letter-spacing: -0.02em;
    color: #F8FAFC;
  }}
  .tagline .accent {{
    display: block;
    color: #FB7185;
    margin-top: 4px;
  }}
  .subline {{
    margin-top: 14px;
    font-size: 16.5px; font-weight: 500; color: #94A3B8; line-height: 1.45;
  }}
  .metrics {{
    margin-top: 26px;
    display: grid;
    grid-template-columns: repeat(2, max-content);
    gap: 11px 12px;
  }}
  .metric-pill {{
    display: inline-flex; align-items: center; gap: 8px;
    padding: 10px 15px;
    border-radius: 10px;
    background: rgba(15, 23, 42, 0.78);
    border: 1px solid rgba(148, 163, 184, 0.25);
    color: #E2E8F0;
    font-size: 14.5px; font-weight: 600;
    white-space: nowrap;
  }}
  .dot {{
    width: 8px; height: 8px; border-radius: 50%; flex-shrink: 0;
  }}
  .right {{
    position: relative; z-index: 2;
    flex: 1;
    display: flex; align-items: center; justify-content: flex-end;
  }}
  .shot-card {{
    border-radius: 11px;
    overflow: hidden;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.75), 0 0 0 1px rgba(255, 255, 255, 0.12);
    background: #141821;
    width: 582px;
  }}
  .shot-card img {{
    display: block;
    width: 582px;
    height: auto;
  }}
</style>
</head>
<body>
  <div class="grid-overlay"></div>
  <section class="left">
    <div class="brand-row">
      <img src="{logo_uri}" alt="Lumen Logo">
      <span class="wordmark">Lumen</span>
      <div class="os-tags">
        <span class="os-tag">macOS</span>
        <span class="os-tag os-tag-win">Windows</span>
      </div>
    </div>
    <h1 class="tagline">
      Millisecond Whole-Disk Search
      <span class="accent">Quick Switch · Free Local AI</span>
    </h1>
    <p class="subline">Native Rust Core · Zero Telemetry · Zero Subscriptions</p>
    <div class="metrics">
      <div class="metric-pill"><span class="dot" style="background:#FB7185"></span>~1 ms / 1.67M files</div>
      <div class="metric-pill"><span class="dot" style="background:#38BDF8"></span>~145 MiB RAM</div>
      <div class="metric-pill"><span class="dot" style="background:#A78BFA"></span>Rust + Swift / Win32</div>
      <div class="metric-pill"><span class="dot" style="background:#34D399"></span>MIT Open Source</div>
    </div>
  </section>
  <section class="right">
    <div class="shot-card">
      <img src="{screenshot_uri}" alt="Lumen Capture">
    </div>
  </section>
</body>
</html>
"""


def optimize_pngs(paths: list[Path], max_bytes: int = 750 * 1024) -> None:
    sys_py = Path("/usr/bin/python3")
    if not sys_py.is_file():
        return
    optimizer_code = (
        "import pathlib, sys\n"
        "from PIL import Image, ImageOps\n"
        "max_b = int(sys.argv[1])\n"
        "for p_str in sys.argv[2:]:\n"
        "    p = pathlib.Path(p_str)\n"
        "    im = Image.open(p).convert('RGB')\n"
        "    im.save(p, format='PNG', optimize=True, compress_level=9)\n"
        "    if p.stat().st_size > max_b:\n"
        "        ImageOps.posterize(im, 7).save(p, format='PNG', optimize=True, compress_level=9)\n"
    )
    subprocess.run(
        [str(sys_py), "-c", optimizer_code, str(max_bytes), *(str(p) for p in paths)],
        check=True,
        timeout=60,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Capture genuine offscreen Lumen.app README & OG preview assets.")
    parser.add_argument("--keep-tmp", action="store_true", help="Keep temporary capture workspace for inspection")
    parser.add_argument(
        "--only",
        choices=["all", "social-preview"],
        default="all",
        help="Render all README assets or only social-preview.png",
    )
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[1]
    corpus_mod_path = repo_root / "scripts/create-demo-corpus.py"
    spec = importlib.util.spec_from_file_location("create_demo_corpus", corpus_mod_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Could not import {corpus_mod_path}")
    corpus_mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(corpus_mod)

    target_dir = repo_root / "target"
    target_dir.mkdir(exist_ok=True)
    tmp_ctx = tempfile.TemporaryDirectory(prefix="readme-capture-", dir=str(target_dir))
    work_dir = Path(tmp_ctx.name).resolve()
    try:
        tmp_sub = work_dir / "tmp"
        tmp_sub.mkdir()
        home_dir = work_dir / "home"
        corpus_dir = home_dir / "Documents/Work"
        app_support = home_dir / "Library/Application Support/Lumen"
        app_support.mkdir(parents=True, exist_ok=True)
        db_path = app_support / "index.sqlite"

        created = corpus_mod.create_corpus(corpus_dir)
        print(f"Prepared {len(created)} synthetic demo files under {corpus_dir}")

        lumen_cli = repo_root / "target/Lumen.app/Contents/Resources/lumen"
        if not lumen_cli.is_file():
            raise SystemExit("Missing target/Lumen.app/Contents/Resources/lumen; run scripts/build-app.sh first.")

        subprocess.run(
            [
                str(lumen_cli),
                "--db",
                str(db_path),
                "index",
                "--root",
                str(corpus_dir),
                "--documents",
                "--bundled-pdf-helper",
            ],
            check=True,
            timeout=60,
        )

        cap_app = build_capture_app(repo_root, work_dir)
        raw_dir = work_dir / "raw"
        raw_dir.mkdir(parents=True, exist_ok=True)

        manifest = {
            "scenarios": [
                {
                    "name": "search-dark",
                    "outputPath": str(raw_dir / "raw-search-dark.png"),
                    "language": "zh",
                    "appearance": "dark",
                    "scopeFolderName": None,
                    "query": "季度营收",
                    "selectFileName": "2026-Q4-产品规划与财务复盘.pdf",
                    "minimumHits": 5,
                    "expectKind": "pdf",
                    "expectPdfPage": 2,
                    "expectActiveSheet": None,
                    "expectMarkdownImageCount": None,
                },
                {
                    "name": "search-light",
                    "outputPath": str(raw_dir / "raw-search-light.png"),
                    "language": "zh",
                    "appearance": "light",
                    "scopeFolderName": "Finance",
                    "query": "预算",
                    "selectFileName": "2026-预算与季度营收对比.xlsx",
                    "minimumHits": 5,
                    "expectKind": "web",
                    "expectPdfPage": None,
                    "expectActiveSheet": 0,
                    "expectMarkdownImageCount": None,
                },
                {
                    "name": "hero-zh",
                    "outputPath": str(raw_dir / "raw-hero-zh.png"),
                    "language": "zh",
                    "appearance": "dark",
                    "scopeFolderName": None,
                    "query": "qingshan",
                    "selectFileName": "青山客户项目方案-2026.md",
                    "minimumHits": 6,
                    "expectKind": "web",
                    "expectPdfPage": None,
                    "expectActiveSheet": None,
                    "expectMarkdownImageCount": 1,
                },
                {
                    "name": "hero-en",
                    "outputPath": str(raw_dir / "raw-hero-en.png"),
                    "language": "en",
                    "appearance": "dark",
                    "scopeFolderName": None,
                    "query": "revenue milestone",
                    "selectFileName": "Q4-Product-Roadmap-2026.pdf",
                    "minimumHits": 5,
                    "expectKind": "pdf",
                    "expectPdfPage": 2,
                    "expectActiveSheet": None,
                    "expectMarkdownImageCount": None,
                },
            ]
        }
        if args.only == "social-preview":
            manifest["scenarios"] = [s for s in manifest["scenarios"] if s["name"] == "hero-en"]
        manifest_path = work_dir / "manifest.json"
        manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")

        env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(home_dir),
            "CFFIXED_USER_HOME": str(home_dir),
            "TMPDIR": str(tmp_sub),
        }
        res = subprocess.run(
            [str(cap_app / "Contents/MacOS/LumenDemoCapture"), str(manifest_path)],
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        if res.returncode != 0:
            raise RuntimeError(
                f"LumenDemoCapture exited {res.returncode}\nSTDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}"
            )
        for line in res.stdout.splitlines():
            if line.startswith("CAPTURE_REPORT:"):
                print(line)

        renderer_bin = build_html_renderer(work_dir)
        html_dir = work_dir / "html"
        html_dir.mkdir(parents=True, exist_ok=True)
        logo_uri = data_uri(repo_root / "assets/readme/lumen-logo.png")
        readme_assets = repo_root / "assets/readme"

        cards = []
        if args.only == "all":
            cards.extend(
                [
                    (
                        "search-dark.html",
                        readme_assets / "search-dark.png",
                        2200,
                        1320,
                        search_card_html(
                            dark=True,
                            title="全格式统一视觉预览 · PDF 匹配页高亮直达（实机截图）",
                            subtitle="⌘Y 面板内嵌预览 · 空格 独立悬浮窗 · Markdown / Word / Excel / 代码离线渲染",
                            badge="⌘Y 内嵌预览 · 空格 独立浮窗",
                            screenshot_uri=data_uri(raw_dir / "raw-search-dark.png"),
                        ),
                    ),
                    (
                        "search-light.html",
                        readme_assets / "search-light.png",
                        2200,
                        1320,
                        search_card_html(
                            dark=False,
                            title="Tab 目录作用域 &amp; 多工作表 Excel 离线预览（实机截图）",
                            subtitle="浅色模式自适应 · Tab 锁定目录面包屑下钻 · 多工作表自动切换与实时高亮",
                            badge="Tab 目录作用域 · ⌘Y 多表预览",
                            screenshot_uri=data_uri(raw_dir / "raw-search-light.png"),
                        ),
                    ),
                    (
                        "lumen-hero-zh.html",
                        readme_assets / "lumen-hero-zh.png",
                        2400,
                        860,
                        hero_html(
                            lang_badge="macOS 原生 · Apple Silicon · Rust + AppKit/SwiftUI",
                            headline_line1="秒搜百万文件，",
                            headline_line2="掌管效率工作流。",
                            subtitle="全盘毫秒检索、文件弹窗秒切、划词直通与离线本地 AI，都在一个快捷键里。",
                            pills=[
                                ("⚡", "~1 ms / 167 万文件"),
                                ("📁", "Quick Switch 弹窗秒切"),
                                ("✨", "划词直通 · 离线 AI"),
                            ],
                            caption="Lumen.app 实机截图 · 全拼毫秒检索 &amp; Markdown 离线插图预览",
                            logo_uri=logo_uri,
                            screenshot_uri=data_uri(raw_dir / "raw-hero-zh.png"),
                        ),
                    ),
                    (
                        "lumen-hero-en.html",
                        readme_assets / "lumen-hero-en.png",
                        2400,
                        860,
                        hero_html(
                            lang_badge="Native macOS · Apple Silicon · Rust + AppKit/SwiftUI",
                            headline_line1="Search Millions in 1 ms.",
                            headline_line2="Run Native Workflows.",
                            subtitle="Instant whole-disk lookup, Open/Save Quick Switch, selection pass-through, and private offline AI—behind one shortcut.",
                            pills=[
                                ("⚡", "~1 ms / 1.67M Files"),
                                ("📁", "Dialog Quick Switch"),
                                ("✨", "Selection &amp; Local AI"),
                            ],
                            caption="Genuine Lumen.app Capture · Matched-Page PDF Highlight",
                            logo_uri=logo_uri,
                            screenshot_uri=data_uri(raw_dir / "raw-hero-en.png"),
                        ),
                    ),
                ]
            )
        cards.append(
            (
                "social-preview.html",
                readme_assets / "social-preview.png",
                1280,
                640,
                social_preview_html(
                    logo_uri=logo_uri,
                    screenshot_uri=data_uri(raw_dir / "raw-hero-en.png"),
                ),
            )
        )

        batch_jobs = []
        out_paths = []
        for html_name, out_path, width, height, html_src in cards:
            html_file = html_dir / html_name
            html_file.write_text(html_src, encoding="utf-8")
            batch_jobs.append(
                {
                    "htmlPath": str(html_file),
                    "outputPath": str(out_path),
                    "width": width,
                    "height": height,
                }
            )
            out_paths.append(out_path)

        batch_path = work_dir / "render-batch.json"
        batch_path.write_text(json.dumps({"jobs": batch_jobs}, indent=2), encoding="utf-8")
        subprocess.run([str(renderer_bin), str(batch_path)], check=True, timeout=90)

        optimize_pngs(out_paths)
        for p in out_paths:
            print(f"Wrote {p.relative_to(repo_root)} ({p.stat().st_size // 1024} KiB)")

        if args.keep_tmp:
            keep_dir = Path("/tmp/lumen-readme-capture-kept")
            if keep_dir.exists():
                shutil.rmtree(keep_dir)
            shutil.copytree(work_dir, keep_dir)
            print(f"Kept temporary capture workspace at {keep_dir}")
    finally:
        tmp_ctx.cleanup()

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
