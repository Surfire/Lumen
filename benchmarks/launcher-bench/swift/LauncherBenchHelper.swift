import AppKit
import ApplicationServices
import AVFoundation
import Carbon
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import ImageIO
import ScreenCaptureKit
import Vision

// MARK: - Keyboard Input Source Guard

@MainActor
private final class KeyboardInputSourceGuard {
    private var savedSource: TISInputSource?

    func lockASCIICapable() {
        if savedSource == nil, let current = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue() {
            savedSource = current
        }
        if let ascii = TISCopyCurrentASCIICapableKeyboardInputSource()?.takeRetainedValue() {
            _ = TISSelectInputSource(ascii)
        }
    }

    func restore() {
        if let saved = savedSource {
            _ = TISSelectInputSource(saved)
            savedSource = nil
        }
    }

    nonisolated static func runSyncOnMain(_ body: @MainActor @Sendable () -> Void) {
        if Thread.isMainThread {
            MainActor.assumeIsolated {
                body()
            }
        } else {
            DispatchQueue.main.sync {
                MainActor.assumeIsolated {
                    body()
                }
            }
        }
    }
}

// MARK: - Closed-Loop Window Inspector

private enum WindowInspector {
    static func parseProcessNames(_ raw: String?) -> [String] {
        guard let raw, !raw.isEmpty else { return [] }
        return raw
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }

    static func findVisibleLauncherWindow(processNames: [String]) -> CGRect? {
        guard !processNames.isEmpty else { return nil }
        let targets = Set(processNames.map { $0.lowercased() })
        guard let infoList = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
            return nil
        }
        var bestRect: CGRect?
        var bestArea: CGFloat = 0
        for entry in infoList {
            guard let owner = entry[kCGWindowOwnerName as String] as? String,
                  targets.contains(owner.lowercased()) else {
                continue
            }
            let layer = (entry[kCGWindowLayer as String] as? NSNumber)?.intValue ?? 0
            if layer < 0 { continue }
            if let alpha = (entry[kCGWindowAlpha as String] as? NSNumber)?.doubleValue, alpha <= 0.05 {
                continue
            }
            guard let boundsDict = entry[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: boundsDict) else {
                continue
            }
            // Exclude tiny menu-bar status icons and invisible helper surfaces.
            if rect.width < 260 || rect.height < 36 { continue }
            let area = rect.width * rect.height
            if area > bestArea {
                bestArea = area
                bestRect = rect
            }
        }
        return bestRect
    }

    static func computeAutoROINorm(windowBounds: CGRect, displayBounds: CGRect) -> (roi: [Double], clipped: Bool) {
        let clipped = windowBounds.minX < displayBounds.minX - 2.0
            || windowBounds.maxX > displayBounds.maxX + 2.0
            || windowBounds.minY < displayBounds.minY - 2.0
            || windowBounds.maxY > displayBounds.maxY + 2.0

        let expandedHeight = max(
            windowBounds.height,
            min(displayBounds.height * 0.56, max(440.0, displayBounds.height * 0.48))
        )
        let padX: CGFloat = 16.0
        let padTop: CGFloat = 12.0
        let padBottom: CGFloat = 24.0

        let rawX = windowBounds.minX - padX
        let rawY = windowBounds.minY - padTop
        let rawW = windowBounds.width + padX * 2.0
        let rawH = expandedHeight + padTop + padBottom

        let dw = max(1.0, displayBounds.width)
        let dh = max(1.0, displayBounds.height)

        let nx = max(0.0, min(0.99, (rawX - displayBounds.minX) / dw))
        let ny = max(0.0, min(0.99, (rawY - displayBounds.minY) / dh))
        let nw = max(0.01, min(1.0 - nx, rawW / dw))
        let nh = max(0.01, min(1.0 - ny, rawH / dh))

        func round4(_ value: Double) -> Double {
            (value * 10000.0).rounded() / 10000.0
        }
        return ([round4(Double(nx)), round4(Double(ny)), round4(Double(nw)), round4(Double(nh))], clipped)
    }

    static func ensureWindowClosedBeforeTrial(
        processNames: [String],
        maxAttempts: Int = 3,
        waitMs: Int = 80
    ) async -> Bool {
        guard !processNames.isEmpty else { return true }
        if findVisibleLauncherWindow(processNames: processNames) == nil {
            return true
        }
        let attempts = max(1, min(3, maxAttempts))
        let perWaitMs = max(20, min(120, waitMs))
        for _ in 0..<attempts {
            KeyInjection.postKey(code: 53)
            try? await Task.sleep(nanoseconds: UInt64(perWaitMs) * 1_000_000)
            if findVisibleLauncherWindow(processNames: processNames) == nil {
                return true
            }
        }
        // Final bounded settle check (total <= 400ms).
        try? await Task.sleep(nanoseconds: 60_000_000)
        return findVisibleLauncherWindow(processNames: processNames) == nil
    }
}

// MARK: - Optical 34-bit Sync Strip

private enum SyncBarSpec {
    static let cellWidth: CGFloat = 8
    static let barHeight: CGFloat = 16
    static let totalBits: Int = 34
    static let labelWidth: CGFloat = 96

    static func encodeBits(timestampMs: UInt32) -> [UInt8] {
        let val = timestampMs & 0x00FF_FFFF
        var bits: [UInt8] = [1, 0, 1, 0]
        for shift in stride(from: 23, through: 0, by: -1) {
            bits.append(UInt8((val >> shift) & 1))
        }
        var checksum: UInt32 = 0
        for nib in 0..<6 {
            checksum ^= (val >> (nib * 4)) & 0xF
        }
        for shift in stride(from: 3, through: 0, by: -1) {
            bits.append(UInt8((checksum >> shift) & 1))
        }
        bits.append(contentsOf: [0, 1])
        return bits
    }
}

@MainActor
private final class SyncBarView: NSView {
    var currentMs: UInt32 = 0 {
        didSet {
            needsDisplay = true
        }
    }

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.black.setFill()
        bounds.fill()

        let bits = SyncBarSpec.encodeBits(timestampMs: currentMs)
        NSColor.white.setFill()
        for (idx, bit) in bits.enumerated() where bit == 1 {
            let rect = NSRect(
                x: CGFloat(idx) * SyncBarSpec.cellWidth,
                y: 0,
                width: SyncBarSpec.cellWidth,
                height: SyncBarSpec.barHeight
            )
            rect.fill()
        }

        let text = String(format: "%07u ms", currentMs)
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .semibold),
            .foregroundColor: NSColor.systemGreen,
        ]
        let textOrigin = NSPoint(
            x: CGFloat(SyncBarSpec.totalBits) * SyncBarSpec.cellWidth + 6,
            y: 1
        )
        text.draw(at: textOrigin, withAttributes: attrs)
    }
}

@MainActor
private final class SyncOverlayController {
    private let panel: NSPanel
    private let barView: SyncBarView
    private var timer: DispatchSourceTimer?
    private let originNs: UInt64

    init(originNs: UInt64) {
        self.originNs = originNs
        let mainID = CGMainDisplayID()
        let mainScreen = NSScreen.screens.first { screen in
            (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID) == mainID
        } ?? NSScreen.main
        let screenFrame = mainScreen?.frame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let width = CGFloat(SyncBarSpec.totalBits) * SyncBarSpec.cellWidth + SyncBarSpec.labelWidth
        let height = SyncBarSpec.barHeight
        let frame = NSRect(
            x: screenFrame.minX,
            y: screenFrame.maxY - height,
            width: width,
            height: height
        )

        let panel = NSPanel(
            contentRect: frame,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.level = .screenSaver
        panel.isOpaque = true
        panel.backgroundColor = .black
        panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle, .stationary]

        let view = SyncBarView(frame: NSRect(origin: .zero, size: frame.size))
        panel.contentView = view
        panel.orderFrontRegardless()

        self.panel = panel
        self.barView = view
    }

    func start() {
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now(), repeating: .milliseconds(8), leeway: .milliseconds(1))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            let nowNs = DispatchTime.now().uptimeNanoseconds
            let elapsedMs = UInt32(min((nowNs &- self.originNs) / 1_000_000, 0x00FF_FFFF))
            self.barView.currentMs = elapsedMs
        }
        timer.resume()
        self.timer = timer
    }

    func stop() {
        timer?.cancel()
        timer = nil
        panel.orderOut(nil)
    }
}

// MARK: - Key Injection

private enum KeyInjection {
    static let keyCodes: [String: CGKeyCode] = [
        "space": 49,
        "return": 36,
        "enter": 36,
        "tab": 48,
        "escape": 53,
        "esc": 53,
        "delete": 51,
        "backspace": 51,
        "a": 0, "b": 11, "c": 8, "d": 2, "e": 14, "f": 3, "g": 5, "h": 4,
        "i": 34, "j": 38, "k": 40, "l": 37, "m": 46, "n": 45, "o": 31, "p": 35,
        "q": 12, "r": 15, "s": 1, "t": 17, "u": 32, "v": 9, "w": 13, "x": 7,
        "y": 16, "z": 6,
        "0": 29, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26,
        "8": 28, "9": 25,
        "f1": 122, "f2": 120, "f3": 99, "f4": 118, "f5": 96, "f6": 97,
        "f7": 98, "f8": 100, "f9": 101, "f10": 109, "f11": 103, "f12": 111,
    ]

    static func parseHotkey(_ spec: String) throws -> (CGEventFlags, CGKeyCode) {
        let parts = spec
            .split(separator: "+")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
            .filter { !$0.isEmpty }
        guard let keyPart = parts.last, let keyCode = keyCodes[keyPart] else {
            throw NSError(domain: "LauncherBench", code: 2, userInfo: [NSLocalizedDescriptionKey: "Invalid hotkey: \(spec)"])
        }
        var flags: CGEventFlags = []
        for mod in parts.dropLast() {
            switch mod {
            case "command", "cmd": flags.insert(.maskCommand)
            case "option", "opt", "alt": flags.insert(.maskAlternate)
            case "control", "ctrl": flags.insert(.maskControl)
            case "shift": flags.insert(.maskShift)
            default:
                throw NSError(domain: "LauncherBench", code: 3, userInfo: [NSLocalizedDescriptionKey: "Unknown modifier: \(mod)"])
            }
        }
        return (flags, keyCode)
    }

    static func postKey(code: CGKeyCode, flags: CGEventFlags = []) {
        let src = CGEventSource(stateID: .privateState)
        if let down = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: true) {
            down.flags = flags
            down.post(tap: .cghidEventTap)
        }
        Thread.sleep(forTimeInterval: 0.01)
        if let up = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: false) {
            up.flags = []
            up.post(tap: .cghidEventTap)
        }
    }

    static func typeUnicodeString(_ text: String, charDelayMs: Int) {
        let src = CGEventSource(stateID: .privateState)
        for ch in text {
            var utf16 = Array(String(ch).utf16)
            if let down = CGEvent(keyboardEventSource: src, virtualKey: 0, keyDown: true) {
                down.flags = []
                down.keyboardSetUnicodeString(stringLength: utf16.count, unicodeString: &utf16)
                down.post(tap: .cghidEventTap)
            }
            if let up = CGEvent(keyboardEventSource: src, virtualKey: 0, keyDown: false) {
                up.flags = []
                up.keyboardSetUnicodeString(stringLength: utf16.count, unicodeString: &utf16)
                up.post(tap: .cghidEventTap)
            }
            if charDelayMs > 0 {
                Thread.sleep(forTimeInterval: Double(charDelayMs) / 1000.0)
            }
        }
    }
}

// MARK: - ScreenCaptureKit Recorder

private final class ScreenRecorder: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private let videoQueue = DispatchQueue(label: "launcher.bench.scstream.video")
    private var stream: SCStream?
    private var assetWriter: AVAssetWriter?
    private var videoInput: AVAssetWriterInput?
    private var pixelAdaptor: AVAssetWriterInputPixelBufferAdaptor?
    private var sessionStarted = false
    private var frameCount = 0
    private var firstError: Error?

    private(set) var recordedWidth: Int = 0
    private(set) var recordedHeight: Int = 0
    private(set) var backingScale: Int = 1

    func start(outputURL: URL, fps: Int) async throws {
        if FileManager.default.fileExists(atPath: outputURL.path) {
            try FileManager.default.removeItem(at: outputURL)
        }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let mainID = CGMainDisplayID()
        guard let display = content.displays.first(where: { $0.displayID == mainID }) ?? content.displays.first else {
            throw NSError(domain: "LauncherBench", code: 10, userInfo: [NSLocalizedDescriptionKey: "No active display found"])
        }

        let mainScale = await MainActor.run { () -> CGFloat in
            NSScreen.screens.first {
                ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID) == mainID
            }?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 1.0
        }
        let scale = Int(mainScale)
        let clampedScale = max(1, min(scale, 2))
        let width = Int(display.width) * clampedScale
        let height = Int(display.height) * clampedScale
        self.recordedWidth = width
        self.recordedHeight = height
        self.backingScale = clampedScale

        let writer = try AVAssetWriter(outputURL: outputURL, fileType: .mp4)
        let settings: [String: Any] = [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
            AVVideoCompressionPropertiesKey: [
                AVVideoAverageBitRateKey: 16_000_000,
                AVVideoExpectedSourceFrameRateKey: fps,
                AVVideoMaxKeyFrameIntervalKey: fps,
            ],
        ]
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
        input.expectsMediaDataInRealTime = true
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(
            assetWriterInput: input,
            sourcePixelBufferAttributes: [
                kCVPixelBufferPixelFormatTypeKey as String: Int(kCVPixelFormatType_32BGRA),
                kCVPixelBufferWidthKey as String: width,
                kCVPixelBufferHeightKey as String: height,
            ]
        )
        guard writer.canAdd(input) else {
            throw NSError(domain: "LauncherBench", code: 11, userInfo: [NSLocalizedDescriptionKey: "Cannot attach AVAssetWriterInput"])
        }
        writer.add(input)
        writer.startWriting()

        let filter = SCContentFilter(display: display, excludingWindows: [])
        let config = SCStreamConfiguration()
        config.width = width
        config.height = height
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, fps)))
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.queueDepth = 8
        config.showsCursor = false

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: videoQueue)

        self.assetWriter = writer
        self.videoInput = input
        self.pixelAdaptor = adaptor
        self.stream = stream

        try await stream.startCapture()
    }

    func stop() async throws -> Int {
        if let stream {
            try await stream.stopCapture()
        }
        let captured = videoQueue.sync { () -> Int in
            self.videoInput?.markAsFinished()
            return self.frameCount
        }
        if let writer = assetWriter {
            await withCheckedContinuation { cont in
                writer.finishWriting {
                    cont.resume()
                }
            }
            if let err = writer.error {
                throw err
            }
        }
        if let firstError {
            throw firstError
        }
        return captured
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        videoQueue.async {
            if self.firstError == nil {
                self.firstError = error
            }
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, CMSampleBufferIsValid(sampleBuffer) else { return }
        guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let statusRaw = attachments.first?[.status] as? Int,
              let status = SCFrameStatus(rawValue: statusRaw),
              status == .complete else {
            return
        }
        guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer),
              let writer = assetWriter,
              let input = videoInput,
              let adaptor = pixelAdaptor else {
            return
        }

        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        if !sessionStarted {
            writer.startSession(atSourceTime: pts)
            sessionStarted = true
        }
        if input.isReadyForMoreMediaData && writer.status == .writing {
            if adaptor.append(pixelBuffer, withPresentationTime: pts) {
                frameCount += 1
            }
        }
    }
}

// MARK: - Vision OCR

private struct OCRLine: Codable {
    let text: String
    let confidence: Float
    let bbox: [Double]
}

private func runVisionOCR(on cgImage: CGImage, roiNorm: [Double]?) throws -> [OCRLine] {
    let targetImage: CGImage
    if let roi = roiNorm, roi.count == 4 {
        let iw = Double(cgImage.width)
        let ih = Double(cgImage.height)
        let cropRect = CGRect(
            x: max(0.0, roi[0] * iw),
            y: max(0.0, roi[1] * ih),
            width: max(1.0, roi[2] * iw),
            height: max(1.0, roi[3] * ih)
        ).integral
        targetImage = cgImage.cropping(to: cropRect) ?? cgImage
    } else {
        targetImage = cgImage
    }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.recognitionLanguages = ["zh-Hans", "en-US"]
    request.usesLanguageCorrection = false

    let handler = VNImageRequestHandler(cgImage: targetImage, options: [:])
    try handler.perform([request])

    let observations = request.results ?? []
    let sorted = observations.sorted { $0.boundingBox.maxY > $1.boundingBox.maxY }
    var lines: [OCRLine] = []
    for obs in sorted {
        guard let top = obs.topCandidates(1).first else { continue }
        let b = obs.boundingBox
        // Convert Vision bottom-left bbox into top-left normalized coordinates.
        let topLeftY = max(0.0, 1.0 - (b.origin.y + b.size.height))
        lines.append(
            OCRLine(
                text: top.string,
                confidence: top.confidence,
                bbox: [b.origin.x, topLeftY, b.size.width, b.size.height]
            )
        )
    }
    return lines
}

// MARK: - Subcommands

private struct PreflightReport: Codable {
    let screen_recording_granted: Bool
    let accessibility_granted: Bool
    let display_width: Int
    let display_height: Int
    let backing_scale: Double
    let refresh_rate_hz: Double
    let instructions: [String]
}

private struct ScheduleTrial: Codable {
    let trial_index: Int
    let round: Int
    let query_id: String
    let category: String
    let query: String
    let expected_filename: String
    let expected_relpath: String
    let capability_check: Bool
}

private struct ScheduleFile: Codable {
    let schedule: [ScheduleTrial]
}

private struct RecordedTrialEvent: Codable {
    let trial_index: Int
    let round: Int
    let query_id: String
    let category: String
    let query: String
    let expected_filename: String
    let capability_check: Bool
    let t0_hotkey_ms: Int
    let t2_last_key_ms: Int
    let t_dismiss_ms: Int
    let state_desync: Bool
}

private struct EventsOutput: Codable {
    let fps: Int
    let video_width: Int
    let video_height: Int
    let backing_scale: Int
    let hotkey: String
    let mode_switch: String?
    let prefix: String
    let roi_mode: String
    let detected_roi_norm: [Double]?
    let roi_clipped: Bool?
    let events: [RecordedTrialEvent]
}

private struct PollNewFileResult: Codable {
    let found: Bool
    let timed_out: Bool
    let discovered_ms: Double?
    let polls: Int
    let expected_filename: String
    let matched_lines: [String]
}

private func parseROINorm(_ raw: String?) -> [Double]? {
    guard let raw, !raw.isEmpty else { return nil }
    let nums = raw.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
    return nums.count == 4 ? nums : nil
}

private func parseArg(_ flag: String, from args: [String]) -> String? {
    guard let idx = args.firstIndex(of: flag), idx + 1 < args.count else { return nil }
    return args[idx + 1]
}

private func runPreflight() throws {
    let screenOK = CGPreflightScreenCaptureAccess()
    let axOK = AXIsProcessTrusted()
    let mainID = CGMainDisplayID()
    let width = CGDisplayPixelsWide(mainID)
    let height = CGDisplayPixelsHigh(mainID)
    let mode = CGDisplayCopyDisplayMode(mainID)
    let refresh = mode?.refreshRate ?? 60.0
    let scale = Double(
        NSScreen.screens.first {
            ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID) == mainID
        }?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 1.0
    )

    var instructions: [String] = []
    if !screenOK {
        instructions.append("Enable Screen Recording for your terminal app in System Settings -> Privacy & Security -> Screen & System Audio Recording.")
    }
    if !axOK {
        instructions.append("Enable Accessibility for your terminal app in System Settings -> Privacy & Security -> Accessibility.")
    }
    let report = PreflightReport(
        screen_recording_granted: screenOK,
        accessibility_granted: axOK,
        display_width: width,
        display_height: height,
        backing_scale: scale,
        refresh_rate_hz: refresh > 0 ? refresh : 60.0,
        instructions: instructions
    )
    let data = try JSONEncoder().encode(report)
    print(String(data: data, encoding: .utf8) ?? "{}")
}

private func runOCRImage(args: [String]) throws {
    guard let imagePath = parseArg("--image", from: args) else {
        throw NSError(domain: "LauncherBench", code: 20, userInfo: [NSLocalizedDescriptionKey: "Missing --image"])
    }
    let url = URL(fileURLWithPath: imagePath)
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
          let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
        throw NSError(domain: "LauncherBench", code: 21, userInfo: [NSLocalizedDescriptionKey: "Failed to load image: \(imagePath)"])
    }
    let roi = parseROINorm(parseArg("--roi", from: args))
    let lines = try runVisionOCR(on: img, roiNorm: roi)
    let data = try JSONEncoder().encode(lines)
    print(String(data: data, encoding: .utf8) ?? "[]")
}

private struct OCRRequest: Codable {
    let image: String
    let roi: [Double]?
}

private func runOCRServer() throws {
    let encoder = JSONEncoder()
    let decoder = JSONDecoder()
    while let line = readLine(strippingNewline: true) {
        if line.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            continue
        }
        guard let reqData = line.data(using: .utf8),
              let req = try? decoder.decode(OCRRequest.self, from: reqData) else {
            print("{\"error\":\"invalid_request\"}")
            fflush(stdout)
            continue
        }
        let url = URL(fileURLWithPath: req.image)
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
              let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
            print("{\"error\":\"image_load_failed\"}")
            fflush(stdout)
            continue
        }
        let lines = try runVisionOCR(on: img, roiNorm: req.roi)
        let out = try encoder.encode(lines)
        print(String(data: out, encoding: .utf8) ?? "[]")
        fflush(stdout)
    }
}

private func runRecordAndDrive(args: [String]) async throws {
    guard let eventsInPath = parseArg("--events-in", from: args),
          let videoOutPath = parseArg("--video-out", from: args),
          let eventsOutPath = parseArg("--events-out", from: args),
          let hotkeySpec = parseArg("--hotkey", from: args) else {
        throw NSError(domain: "LauncherBench", code: 30, userInfo: [NSLocalizedDescriptionKey: "Missing required flags for record-and-drive"])
    }
    let fps = Int(parseArg("--fps", from: args) ?? "60") ?? 60
    let modeSwitch = parseArg("--mode-switch", from: args)
    let prefix = parseArg("--prefix", from: args) ?? ""
    let charDelayMs = Int(parseArg("--char-delay-ms", from: args) ?? "25") ?? 25
    let settleMs = Int(parseArg("--settle-ms", from: args) ?? "450") ?? 450
    let captureMs = Int(parseArg("--capture-ms", from: args) ?? "900") ?? 900
    let cooldownMs = Int(parseArg("--cooldown-ms", from: args) ?? "400") ?? 400
    let dismissEscapes = Int(parseArg("--dismiss-escapes", from: args) ?? "2") ?? 2
    let processNames = WindowInspector.parseProcessNames(parseArg("--process-names", from: args))
    let roiMode = (parseArg("--roi-mode", from: args) ?? "manual").lowercased()

    let (hotkeyFlags, hotkeyCode) = try KeyInjection.parseHotkey(hotkeySpec)
    let scheduleData = try Data(contentsOf: URL(fileURLWithPath: eventsInPath))
    let scheduleFile = try JSONDecoder().decode(ScheduleFile.self, from: scheduleData)

    let inputGuard = await MainActor.run { () -> KeyboardInputSourceGuard in
        let guardObj = KeyboardInputSourceGuard()
        guardObj.lockASCIICapable()
        return guardObj
    }
    defer {
        KeyboardInputSourceGuard.runSyncOnMain {
            inputGuard.restore()
        }
    }

    let originNs = DispatchTime.now().uptimeNanoseconds
    let overlay = await MainActor.run { () -> SyncOverlayController in
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let ctrl = SyncOverlayController(originNs: originNs)
        ctrl.start()
        return ctrl
    }

    let recorder = ScreenRecorder()
    try await recorder.start(outputURL: URL(fileURLWithPath: videoOutPath), fps: fps)
    try await Task.sleep(nanoseconds: 500_000_000)

    let mainBounds = CGDisplayBounds(CGMainDisplayID())
    CGWarpMouseCursorPosition(CGPoint(x: mainBounds.minX + 24, y: mainBounds.minY + 80))

    var recordedEvents: [RecordedTrialEvent] = []
    var detectedROINorm: [Double]?
    var detectedROIClipped: Bool?
    func elapsedMs() -> Int {
        Int((DispatchTime.now().uptimeNanoseconds &- originNs) / 1_000_000)
    }

    for trial in scheduleFile.schedule {
        let closedBeforeTrial = await WindowInspector.ensureWindowClosedBeforeTrial(processNames: processNames)
        if !closedBeforeTrial {
            let tMark = elapsedMs()
            recordedEvents.append(
                RecordedTrialEvent(
                    trial_index: trial.trial_index,
                    round: trial.round,
                    query_id: trial.query_id,
                    category: trial.category,
                    query: trial.query,
                    expected_filename: trial.expected_filename,
                    capability_check: trial.capability_check,
                    t0_hotkey_ms: tMark,
                    t2_last_key_ms: tMark,
                    t_dismiss_ms: tMark,
                    state_desync: true
                )
            )
            continue
        }

        let t0 = elapsedMs()
        KeyInjection.postKey(code: hotkeyCode, flags: hotkeyFlags)
        try await Task.sleep(nanoseconds: UInt64(max(50, settleMs)) * 1_000_000)

        if detectedROINorm == nil && !processNames.isEmpty {
            if let winRect = WindowInspector.findVisibleLauncherWindow(processNames: processNames) {
                let computed = WindowInspector.computeAutoROINorm(windowBounds: winRect, displayBounds: mainBounds)
                detectedROINorm = computed.roi
                detectedROIClipped = computed.clipped
            }
        }

        if let modeSwitch, !modeSwitch.isEmpty {
            KeyInjection.typeUnicodeString(modeSwitch, charDelayMs: charDelayMs)
            try await Task.sleep(nanoseconds: 120_000_000)
            KeyInjection.postKey(code: 36)
            try await Task.sleep(nanoseconds: 250_000_000)
        }

        if !prefix.isEmpty {
            KeyInjection.typeUnicodeString(prefix, charDelayMs: charDelayMs)
            try await Task.sleep(nanoseconds: 40_000_000)
        }

        KeyInjection.typeUnicodeString(trial.query, charDelayMs: charDelayMs)
        let t2 = elapsedMs()

        try await Task.sleep(nanoseconds: UInt64(max(100, captureMs)) * 1_000_000)
        let tDismiss = elapsedMs()
        for escIdx in 0..<max(1, dismissEscapes) {
            KeyInjection.postKey(code: 53)
            if escIdx + 1 < dismissEscapes {
                try await Task.sleep(nanoseconds: 80_000_000)
            }
        }
        try await Task.sleep(nanoseconds: UInt64(max(100, cooldownMs)) * 1_000_000)

        recordedEvents.append(
            RecordedTrialEvent(
                trial_index: trial.trial_index,
                round: trial.round,
                query_id: trial.query_id,
                category: trial.category,
                query: trial.query,
                expected_filename: trial.expected_filename,
                capability_check: trial.capability_check,
                t0_hotkey_ms: t0,
                t2_last_key_ms: t2,
                t_dismiss_ms: tDismiss,
                state_desync: false
            )
        )
    }

    try await Task.sleep(nanoseconds: 300_000_000)
    let capturedFrames = try await recorder.stop()
    await MainActor.run {
        overlay.stop()
    }

    let output = EventsOutput(
        fps: fps,
        video_width: recorder.recordedWidth,
        video_height: recorder.recordedHeight,
        backing_scale: recorder.backingScale,
        hotkey: hotkeySpec,
        mode_switch: modeSwitch,
        prefix: prefix,
        roi_mode: roiMode,
        detected_roi_norm: detectedROINorm,
        roi_clipped: detectedROIClipped,
        events: recordedEvents
    )
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    try encoder.encode(output).write(to: URL(fileURLWithPath: eventsOutPath))

    let summary = ["status": "ok", "trials": "\(recordedEvents.count)", "frames": "\(capturedFrames)"]
    print(String(data: try JSONEncoder().encode(summary), encoding: .utf8) ?? "{}")
}

private func runPollNewFile(args: [String]) async throws {
    guard let hotkeySpec = parseArg("--hotkey", from: args),
          let query = parseArg("--query", from: args),
          let expected = parseArg("--expected", from: args) else {
        throw NSError(domain: "LauncherBench", code: 40, userInfo: [NSLocalizedDescriptionKey: "Missing required flags for poll-new-file"])
    }
    let modeSwitch = parseArg("--mode-switch", from: args)
    let prefix = parseArg("--prefix", from: args) ?? ""
    let timeoutS = Double(parseArg("--timeout-s", from: args) ?? "30") ?? 30.0
    let pollMs = Int(parseArg("--poll-ms", from: args) ?? "200") ?? 200
    let roi = parseROINorm(parseArg("--roi", from: args))
    let processNames = WindowInspector.parseProcessNames(parseArg("--process-names", from: args))
    let (hotkeyFlags, hotkeyCode) = try KeyInjection.parseHotkey(hotkeySpec)

    let inputGuard = await MainActor.run { () -> KeyboardInputSourceGuard in
        let guardObj = KeyboardInputSourceGuard()
        guardObj.lockASCIICapable()
        return guardObj
    }
    defer {
        KeyboardInputSourceGuard.runSyncOnMain {
            inputGuard.restore()
        }
    }

    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    let mainID = CGMainDisplayID()
    guard let display = content.displays.first(where: { $0.displayID == mainID }) ?? content.displays.first else {
        throw NSError(domain: "LauncherBench", code: 41, userInfo: [NSLocalizedDescriptionKey: "No active display"])
    }
    let filter = SCContentFilter(display: display, excludingWindows: [])
    let config = SCStreamConfiguration()
    let mainScale = await MainActor.run { () -> CGFloat in
        NSScreen.screens.first {
            ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID) == mainID
        }?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 1.0
    }
    let scale = Int(mainScale)
    config.width = Int(display.width) * max(1, min(scale, 2))
    config.height = Int(display.height) * max(1, min(scale, 2))
    config.showsCursor = false

    let mainBounds = CGDisplayBounds(mainID)
    CGWarpMouseCursorPosition(CGPoint(x: mainBounds.minX + 24, y: mainBounds.minY + 80))

    let expectedLower = expected.lowercased()
    let stemLower = URL(fileURLWithPath: expected).deletingPathExtension().lastPathComponent.lowercased()
    let startNs = DispatchTime.now().uptimeNanoseconds
    let deadlineNs = startNs + UInt64(timeoutS * 1_000_000_000.0)
    var polls = 0

    while DispatchTime.now().uptimeNanoseconds < deadlineNs {
        polls += 1
        let closedBeforePoll = await WindowInspector.ensureWindowClosedBeforeTrial(processNames: processNames)
        if !closedBeforePoll {
            try await Task.sleep(nanoseconds: UInt64(max(50, pollMs)) * 1_000_000)
            continue
        }
        KeyInjection.postKey(code: hotkeyCode, flags: hotkeyFlags)
        try await Task.sleep(nanoseconds: 180_000_000)

        if let modeSwitch, !modeSwitch.isEmpty {
            KeyInjection.typeUnicodeString(modeSwitch, charDelayMs: 12)
            try await Task.sleep(nanoseconds: 80_000_000)
            KeyInjection.postKey(code: 36)
            try await Task.sleep(nanoseconds: 160_000_000)
        }
        if !prefix.isEmpty {
            KeyInjection.typeUnicodeString(prefix, charDelayMs: 10)
            try await Task.sleep(nanoseconds: 30_000_000)
        }
        KeyInjection.typeUnicodeString(query, charDelayMs: 10)
        try await Task.sleep(nanoseconds: 180_000_000)

        let shot = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        let lines = try runVisionOCR(on: shot, roiNorm: roi)
        let typedLower = (prefix + query).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let queryLower = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let fallbackMarkers = ["search google", "search web", "search bing", "open link", "搜索 google", "打开链接", "http://", "https://", "ask ai", "in finder", "search amazon", "search wikipedia", "search duckduckgo", "search spotlight"]
        var strippedInputBar = false
        var candidates: [OCRLine] = []
        for line in lines {
            let low = line.text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if low.isEmpty { continue }
            let y = line.bbox.count >= 2 ? line.bbox[1] : 1.0
            if y < 0.12 && (!typedLower.isEmpty || !queryLower.isEmpty) && (
                (!typedLower.isEmpty && low.contains(typedLower))
                || (!queryLower.isEmpty && low.contains(queryLower))
                || (!stemLower.isEmpty && low.contains(stemLower))
            ) {
                strippedInputBar = true
                continue
            }
            candidates.append(line)
        }
        if !strippedInputBar, let first = candidates.first {
            let low = first.text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let y = first.bbox.count >= 2 ? first.bbox[1] : 1.0
            if y < 0.25 && (
                (!typedLower.isEmpty && low.contains(typedLower))
                || (!queryLower.isEmpty && low.contains(queryLower) && low.count <= queryLower.count + 2)
            ) {
                candidates.removeFirst()
            }
        }
        let topCandidates = Array(candidates.prefix(10))
        var topLines: [String] = []
        var hit = false
        for idx in 0..<topCandidates.count {
            let cur = topCandidates[idx].text
            topLines.append(cur)
            let curLow = cur.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let nxtLow = idx + 1 < topCandidates.count
                ? topCandidates[idx + 1].text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                : ""
            if fallbackMarkers.contains(where: { curLow.contains($0) || nxtLow.contains($0) }) {
                continue
            }
            if curLow.contains(expectedLower) || (!stemLower.isEmpty && curLow.contains(stemLower)) {
                hit = true
            }
        }

        KeyInjection.postKey(code: 53)
        try await Task.sleep(nanoseconds: 60_000_000)
        KeyInjection.postKey(code: 53)
        if let modeSwitch, !modeSwitch.isEmpty {
            try await Task.sleep(nanoseconds: 60_000_000)
            KeyInjection.postKey(code: 53)
        }

        if hit {
            let elapsedMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            let result = PollNewFileResult(
                found: true,
                timed_out: false,
                discovered_ms: (elapsedMs * 100.0).rounded() / 100.0,
                polls: polls,
                expected_filename: expected,
                matched_lines: Array(topLines.prefix(5))
            )
            print(String(data: try JSONEncoder().encode(result), encoding: .utf8) ?? "{}")
            return
        }
        try await Task.sleep(nanoseconds: UInt64(max(50, pollMs)) * 1_000_000)
    }

    let timeoutResult = PollNewFileResult(
        found: false,
        timed_out: true,
        discovered_ms: nil,
        polls: polls,
        expected_filename: expected,
        matched_lines: []
    )
    print(String(data: try JSONEncoder().encode(timeoutResult), encoding: .utf8) ?? "{}")
}

// MARK: - Entrypoint

@MainActor
private func finishAppLoop() {
    NSApplication.shared.stop(nil)
    let event = NSEvent.otherEvent(
        with: .applicationDefined,
        location: .zero,
        modifierFlags: [],
        timestamp: 0,
        windowNumber: 0,
        context: nil,
        subtype: 0,
        data1: 0,
        data2: 0
    )
    if let event {
        NSApplication.shared.postEvent(event, atStart: true)
    }
}

private func runAsyncBlocking(_ body: @escaping @Sendable () async throws -> Void) throws {
    let lock = NSLock()
    final class Box: @unchecked Sendable {
        var error: Error?
        var done = false
    }
    let box = Box()
    Task.detached {
        var caught: Error?
        do {
            try await body()
        } catch {
            caught = error
        }
        lock.withLock {
            box.error = caught
            box.done = true
        }
    }
    while true {
        let (isDone, err) = lock.withLock { (box.done, box.error) }
        if isDone {
            if let err { throw err }
            return
        }
        RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.01))
    }
}

@main
enum LauncherBenchHelperMain {
    static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        guard let subcommand = args.first else {
            fputs("Usage: launcher-bench-helper <preflight|ocr-image|record-and-drive|poll-new-file> [options]\n", stderr)
            Foundation.exit(2)
        }
        let rest = Array(args.dropFirst())
        do {
            switch subcommand {
            case "preflight":
                try runPreflight()
            case "ocr-image":
                try runOCRImage(args: rest)
            case "ocr-server":
                try runOCRServer()
            case "record-and-drive":
                let app = NSApplication.shared
                app.setActivationPolicy(.accessory)
                final class ExitBox: @unchecked Sendable {
                    var error: Error?
                }
                let exitBox = ExitBox()
                Task.detached {
                    do {
                        try await runRecordAndDrive(args: rest)
                    } catch {
                        exitBox.error = error
                    }
                    await MainActor.run {
                        finishAppLoop()
                    }
                }
                app.run()
                if let err = exitBox.error {
                    throw err
                }
            case "poll-new-file":
                try runAsyncBlocking {
                    try await runPollNewFile(args: rest)
                }
            default:
                fputs("Unknown subcommand: \(subcommand)\n", stderr)
                Foundation.exit(2)
            }
        } catch {
            fputs("Error: \(error.localizedDescription)\n", stderr)
            Foundation.exit(1)
        }
    }
}
