import Foundation
import ImageIO
import Vision

/// On-demand offline image OCR helper for Clipboard image entries (`#168`).
/// Strictly invoked only on explicit user request (`⌘K` or inline OCR button) — never during background capture.
enum ClipboardImageOCR {
    enum Outcome: Equatable, Sendable {
        case text(String)
        case empty
        case failed
    }

    nonisolated static let maxBytes = 12 * 1024 * 1024
    nonisolated static let maxPixels = 32_000_000
    nonisolated static let maxTextBytes = 2 * 1024 * 1024
    nonisolated static let recognitionLanguages = ["zh-Hans", "en-US"]

    /// Runs Vision text recognition off `@MainActor` on a `.userInitiated` detached task.
    nonisolated static func recognizeText(fromPNGData data: Data) async -> Outcome {
        await Task.detached(priority: .userInitiated) {
            recognizeTextSync(fromImageData: data)
        }.value
    }

    nonisolated static func recognizeTextSync(fromImageData bytes: Data) -> Outcome {
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard !bytes.isEmpty, bytes.count <= maxBytes,
              let source = CGImageSourceCreateWithData(bytes as CFData, options),
              CGImageSourceGetCount(source) >= 1,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, options) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int, width > 0,
              let height = properties[kCGImagePropertyPixelHeight] as? Int, height > 0,
              width <= maxPixels / height,
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, options) else {
            return .failed
        }
        let orientation = (properties[kCGImagePropertyOrientation] as? UInt32)
            .flatMap(CGImagePropertyOrientation.init(rawValue:)) ?? .up
        return recognizeText(from: cgImage, orientation: orientation)
    }

    nonisolated static func recognizeText(
        from cgImage: CGImage,
        orientation: CGImagePropertyOrientation = .up
    ) -> Outcome {
        guard cgImage.width > 0,
              cgImage.height > 0,
              cgImage.width <= maxPixels / cgImage.height else {
            return .failed
        }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.recognitionLanguages = recognitionLanguages
        request.automaticallyDetectsLanguage = true

        let handler = VNImageRequestHandler(cgImage: cgImage, orientation: orientation)
        let observations: [VNRecognizedTextObservation]
        do {
            try handler.perform([request])
            observations = request.results ?? []
        } catch {
            // Fall back to `.fast` CPU recognition when neural `.accurate` fails (e.g. headless VMs / Rosetta 2).
            let fallback = VNRecognizeTextRequest()
            fallback.recognitionLevel = .fast
            let supported = Set((try? fallback.supportedRecognitionLanguages()) ?? [])
            let langs = recognitionLanguages.filter { supported.isEmpty || supported.contains($0) }
            fallback.recognitionLanguages = langs.isEmpty ? ["en-US"] : langs
            do {
                try handler.perform([fallback])
                observations = fallback.results ?? []
            } catch {
                return .failed
            }
        }

        let lines = observations
            .compactMap { $0.topCandidates(1).first?.string.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        let extracted = lines.joined(separator: "\n")
        guard extracted.utf8.count <= maxTextBytes else { return .failed }
        return extracted.isEmpty ? .empty : .text(extracted)
    }
}
