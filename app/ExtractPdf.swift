import Darwin
import Foundation
import PDFKit

struct ExtractedPage: Encodable {
    let page: Int
    let text: String
}

let maxPdfBytes = 24 * 1024 * 1024
let maxPages = 350
let maxTextBytes = 2 * 1024 * 1024
let batchHandshake: [UInt8] = Array("LUMNBT01".utf8)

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

func utf8Prefix(_ text: String, maxBytes: Int) -> String {
    if text.utf8.count <= maxBytes { return text }
    var end = text.startIndex
    var used = 0
    for scalar in text.unicodeScalars {
        let len = scalar.utf8.count
        if used + len > maxBytes { break }
        used += len
        end = text.unicodeScalars.index(after: end)
    }
    return String(text[..<end])
}

func extractPdf(_ bytes: Data, pagesMode: Bool) -> (UInt8, Data) {
    guard !bytes.isEmpty, bytes.count <= maxPdfBytes,
          let pdf = PDFDocument(data: bytes) else {
        return (2, Data())
    }
    if pdf.isLocked {
        _ = pdf.unlock(withPassword: "")
    }
    guard !pdf.isLocked, pdf.pageCount > 0 else {
        return (2, Data())
    }
    let pageLimit = min(pdf.pageCount, maxPages)
    var size = 0
    var pages: [ExtractedPage] = []
    for i in 0..<pageLimit {
        if let text = pdf.page(at: i)?.string, !text.isEmpty {
            let remaining = maxTextBytes - size - 1
            if remaining <= 0 { break }
            let slice: String
            let truncated: Bool
            if text.utf8.count <= remaining {
                slice = text
                truncated = false
            } else {
                slice = utf8Prefix(text, maxBytes: remaining)
                truncated = true
            }
            if !slice.isEmpty {
                size += slice.utf8.count + 1
                pages.append(ExtractedPage(page: i + 1, text: slice))
            }
            if truncated { break }
        }
    }
    guard pages.contains(where: { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else {
        return (4, Data())
    }
    if pagesMode {
        guard let output = try? JSONEncoder().encode(pages) else { return (3, Data()) }
        return (0, output)
    }
    return (0, Data(pages.map { $0.text + "\n" }.joined().utf8))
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
let batchMode = args.contains("--batch")
let pagesMode = args.contains("--pages-v1")

if batchMode {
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
                if Int(reqLen) > maxPdfBytes {
                    _ = writeFrame(status: 2, payload: Data())
                    exit(2)
                }
                switch readExact(STDIN_FILENO, Int(reqLen)) {
                case .data(let payload):
                    let (status, out) = extractPdf(payload, pagesMode: pagesMode)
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

let bytes = FileHandle.standardInput.readData(ofLength: maxPdfBytes + 1)
let (status, output) = extractPdf(bytes, pagesMode: pagesMode)
guard status == 0 else { exit(Int32(status)) }
FileHandle.standardOutput.write(output)
