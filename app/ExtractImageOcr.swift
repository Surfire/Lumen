import Darwin
import Foundation
import ImageIO
import Vision

let maxBytes = 12 * 1024 * 1024
let maxPixels = 32_000_000
let maxText = 2 * 1024 * 1024
let batchHandshake: [UInt8] = Array("LUMNBT01".utf8)
let allowedFormats = Set(["public.png", "public.jpeg", "public.heic", "public.heif", "org.webmproject.webp"])

// The indexer sends only bytes opened by its local-file reader. Standalone
// path use must also disable materialization before inspecting any ancestor.
func openLocalImage(_ path: String) -> FileHandle? {
    guard path.utf8.count < Int(PATH_MAX),
          setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
                         IOPOL_SCOPE_THREAD, IOPOL_MATERIALIZE_DATALESS_FILES_OFF) == 0 else { return nil }
    let absolute = path.hasPrefix("/") ? path : FileManager.default.currentDirectoryPath + "/" + path
    let parts = absolute.split(separator: "/")
    guard !parts.isEmpty, !parts.contains("..") else { return nil }
    var prefix = ""
    var info = stat()
    let dataless = UInt32(SF_DATALESS)
    for part in parts.dropLast() {
        prefix += "/" + part
        guard lstat(prefix, &info) == 0, (info.st_mode & S_IFMT) == S_IFDIR,
              info.st_flags & dataless == 0 else { return nil }
    }
    guard lstat(absolute, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
          info.st_flags & dataless == 0, info.st_size <= maxBytes else { return nil }
    let fd = open(absolute, O_RDONLY | O_NOFOLLOW_ANY | O_NONBLOCK)
    guard fd >= 0 else { return nil }
    guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
          info.st_flags & dataless == 0, info.st_size <= maxBytes else {
        close(fd)
        return nil
    }
    return FileHandle(fileDescriptor: fd, closeOnDealloc: true)
}

func recognizeImage(_ bytes: Data) -> (UInt8, Data) {
    let options = [kCGImageSourceShouldCache: false] as CFDictionary
    guard !bytes.isEmpty, bytes.count <= maxBytes,
          let source = CGImageSourceCreateWithData(bytes as CFData, options),
          let format = CGImageSourceGetType(source), allowedFormats.contains(format as String),
          CGImageSourceGetCount(source) == 1,
          let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, options) as? [CFString: Any],
          let width = properties[kCGImagePropertyPixelWidth] as? Int, width > 0,
          let height = properties[kCGImagePropertyPixelHeight] as? Int, height > 0,
          width <= maxPixels / height,
          let image = CGImageSourceCreateImageAtIndex(source, 0, options) else {
        return (2, Data())
    }
    let orientation = (properties[kCGImagePropertyOrientation] as? UInt32)
        .flatMap(CGImagePropertyOrientation.init(rawValue:)) ?? .up
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.recognitionLanguages = ["zh-Hans", "en-US"]
    request.automaticallyDetectsLanguage = true
    let handler = VNImageRequestHandler(cgImage: image, orientation: orientation)
    let results: [VNRecognizedTextObservation]
    do {
        try handler.perform([request])
        results = request.results ?? []
    } catch {
        // Headless Intel macOS VMs and Rosetta 2 can fail neural `.accurate` Vision execution;
        // fall back to `.fast` CPU recognition only when `.accurate` throws.
        let fallback = VNRecognizeTextRequest()
        fallback.recognitionLevel = .fast
        let supported = Set((try? fallback.supportedRecognitionLanguages()) ?? [])
        let languages = ["zh-Hans", "en-US"].filter { supported.isEmpty || supported.contains($0) }
        fallback.recognitionLanguages = languages.isEmpty ? ["en-US"] : languages
        do {
            try handler.perform([fallback])
            results = fallback.results ?? []
        } catch {
            return (2, Data())
        }
    }
    let text = results.compactMap { $0.topCandidates(1).first?.string }.joined(separator: "\n")
    guard text.utf8.count <= maxText else { return (3, Data()) }
    return (0, Data(text.utf8))
}

func writeAll(_ fd: Int32, _ bytes: UnsafeRawPointer, _ count: Int) -> Bool {
    var written = 0
    while written < count {
        let n = Darwin.write(fd, bytes.advanced(by: written), count - written)
        if n > 0 {
            written += n
        } else if n < 0 && errno == EINTR {
            continue
        } else {
            return false
        }
    }
    return true
}

func writeData(_ fd: Int32, _ data: Data) -> Bool {
    if data.isEmpty { return true }
    return data.withUnsafeBytes { raw in
        guard let base = raw.baseAddress else { return true }
        return writeAll(fd, base, data.count)
    }
}

enum ReadExactResult {
    case eof
    case data(Data)
    case truncated
}

func readExact(_ fd: Int32, _ count: Int) -> ReadExactResult {
    if count == 0 { return .data(Data()) }
    var buf = Data(count: count)
    var total = 0
    let ok = buf.withUnsafeMutableBytes { raw -> Bool in
        guard let base = raw.baseAddress else { return false }
        while total < count {
            let n = Darwin.read(fd, base.advanced(by: total), count - total)
            if n > 0 {
                total += n
            } else if n == 0 {
                return false
            } else if errno == EINTR {
                continue
            } else {
                return false
            }
        }
        return true
    }
    if ok { return .data(buf) }
    return total == 0 ? .eof : .truncated
}

func writeFrame(status: UInt8, payload: Data) -> Bool {
    var header = [UInt8](repeating: 0, count: 5)
    header[0] = status
    let len = UInt32(payload.count).bigEndian
    withUnsafeBytes(of: len) { raw in
        for i in 0..<4 { header[1 + i] = raw[i] }
    }
    return header.withUnsafeBytes { raw in
        guard let base = raw.baseAddress else { return false }
        return writeAll(STDOUT_FILENO, base, 5)
    } && writeData(STDOUT_FILENO, payload)
}

let args = Array(CommandLine.arguments.dropFirst())
if args == ["--batch"] {
    _ = setiopolicy_np(
        IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
        IOPOL_SCOPE_PROCESS,
        IOPOL_MATERIALIZE_DATALESS_FILES_OFF
    )
    let okHandshake = batchHandshake.withUnsafeBytes { raw in
        guard let base = raw.baseAddress else { return false }
        return writeAll(STDOUT_FILENO, base, batchHandshake.count)
    }
    guard okHandshake else { exit(2) }
    while true {
        let keepGoing: Bool = autoreleasepool {
            switch readExact(STDIN_FILENO, 4) {
            case .eof:
                return false
            case .truncated:
                exit(2)
            case .data(let lenData):
                let reqLen = lenData.withUnsafeBytes { raw -> UInt32 in
                    UInt32(bigEndian: raw.load(as: UInt32.self))
                }
                if reqLen == 0 { return false }
                if Int(reqLen) > maxBytes {
                    _ = writeFrame(status: 2, payload: Data())
                    exit(2)
                }
                switch readExact(STDIN_FILENO, Int(reqLen)) {
                case .data(let payload):
                    let (status, out) = recognizeImage(payload)
                    if !writeFrame(status: status, payload: out) { exit(2) }
                    return true
                case .eof, .truncated:
                    exit(2)
                }
            }
        }
        if !keepGoing { break }
    }
    exit(0)
}

let input: FileHandle
if args.isEmpty || args == ["-"] {
    input = FileHandle.standardInput
} else if args.count == 1, let file = openLocalImage(args[0]) {
    input = file
} else {
    exit(2)
}
let bytes = input.readData(ofLength: maxBytes + 1)
let (status, output) = recognizeImage(bytes)
guard status == 0 else { exit(Int32(status)) }
FileHandle.standardOutput.write(output)
