#if os(macOS)
import SwiftUI

/// Embed as one region below the selected row, or to the right of the same
/// results list on wider layouts. The launcher owns focus, keyboard, and selection.
public struct MacInlinePreviewView: View {
    public enum Language { case simplifiedChinese, english }
    public let state: InlinePreviewState
    private let image: NSImage?
    public let language: Language
    private let onWebContainerReady: ((DocumentWebPreviewContainer?) -> Void)?
    public init(state: InlinePreviewState, image: NSImage?, language: Language) {
        self.state = state
        self.image = image
        self.language = language
        self.onWebContainerReady = nil
    }
    init(
        state: InlinePreviewState,
        image: NSImage?,
        language: Language,
        onWebContainerReady: ((DocumentWebPreviewContainer?) -> Void)?
    ) {
        self.state = state
        self.image = image
        self.language = language
        self.onWebContainerReady = onWebContainerReady
    }

    private func label(_ zh: String, _ en: String) -> String {
        switch language {
        case .simplifiedChinese: return zh
        case .english: return en
        }
    }

    static func pixelOrPointAspectSize(of image: NSImage) -> CGSize {
        if let rep = image.representations.first, rep.pixelsWide > 0, rep.pixelsHigh > 0 {
            return CGSize(width: rep.pixelsWide, height: rep.pixelsHigh)
        }
        return image.size
    }

    static func fittedVisualSize(imageSize: CGSize, in containerSize: CGSize) -> CGSize {
        guard imageSize.width.isFinite, imageSize.height.isFinite,
              containerSize.width.isFinite, containerSize.height.isFinite,
              imageSize.width > 0, imageSize.height > 0,
              containerSize.width > 0, containerSize.height > 0 else {
            return .zero
        }
        let scale = min(containerSize.width / imageSize.width, containerSize.height / imageSize.height)
        return CGSize(
            width: max(1, floor(imageSize.width * scale)),
            height: max(1, floor(imageSize.height * scale))
        )
    }

    static func visualHeightWithSupplement(availableHeight: CGFloat, hasCaption: Bool) -> CGFloat {
        let captionHeight: CGFloat = hasCaption ? 22 : 0
        let dividerHeight: CGFloat = 17
        let remaining = max(0, availableHeight - captionHeight - dividerHeight)
        let minSupplement: CGFloat = 96
        if remaining <= minSupplement {
            return floor(remaining * 0.60)
        }
        return max(0, min(remaining - minSupplement, floor(remaining * 0.72)))
    }

    public var body: some View {
        Group {
            switch state {
            case .closed:
                EmptyView()
            case .loading:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(label("正在加载本地预览", "Loading local preview"))
                }
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            case .downloading(_, let fraction):
                HStack(spacing: 8) {
                    if let fraction {
                        ZStack {
                            Circle().strokeBorder(.quaternary, lineWidth: 2)
                            Circle().inset(by: 1).trim(from: 0, to: fraction)
                                .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                                .rotationEffect(.degrees(-90))
                        }
                        .frame(width: 16, height: 16)
                        .accessibilityHidden(true)
                        let percent = Int((fraction * 100).rounded())
                        Text(label("正在从云端同步 \(percent)%", "Downloading from cloud \(percent)%"))
                            .monospacedDigit()
                    } else {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                        Text(label("正在从云端同步…", "Downloading from cloud…"))
                    }
                }
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            case .unavailable(_, let error):
                Label(reason(error), systemImage: "doc.questionmark")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            case .ready(_, let content):
                if let richHTML = content.richHTML {
                    DocumentWebPreviewRepresentable(
                        content: richHTML,
                        chinese: language == .simplifiedChinese,
                        onContainerReady: onWebContainerReady
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if let qlURL = content.quickLookURL {
                    VStack(alignment: .leading, spacing: 8) {
                        if let evidence = content.evidence {
                            PinnedMatchBannerView(evidence: evidence, chinese: language == .simplifiedChinese)
                        }
                        EmbeddedQuickLookRepresentable(url: qlURL)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if let visual = content.visual {
                    let captions = visualCaptions(for: visual)
                    let hasSupplement = content.text != nil || content.evidence != nil
                    if hasSupplement {
                        GeometryReader { proxy in
                            let visualBudget = Self.visualHeightWithSupplement(
                                availableHeight: proxy.size.height,
                                hasCaption: captions.visible != nil
                            )
                            VStack(alignment: .leading, spacing: 8) {
                                if let visibleCaption = captions.visible {
                                    Text(visibleCaption)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                if let image {
                                    let fitted = Self.fittedVisualSize(
                                        imageSize: Self.pixelOrPointAspectSize(of: image),
                                        in: CGSize(width: proxy.size.width, height: visualBudget)
                                    )
                                    fittedBitmap(image: image, size: fitted, accessibilityCaption: captions.accessibility)
                                        .frame(width: proxy.size.width, height: fitted.height, alignment: .center)
                                } else {
                                    Text(label("预览无法解码", "Preview could not be decoded"))
                                        .foregroundStyle(.secondary)
                                }
                                Divider()
                                ScrollView {
                                    supplementBlocks(content: content)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                            }
                            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else {
                        VStack(alignment: .leading, spacing: 6) {
                            if let visibleCaption = captions.visible {
                                Text(visibleCaption)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            if let image {
                                GeometryReader { proxy in
                                    let fitted = Self.fittedVisualSize(
                                        imageSize: Self.pixelOrPointAspectSize(of: image),
                                        in: proxy.size
                                    )
                                    fittedBitmap(image: image, size: fitted, accessibilityCaption: captions.accessibility)
                                        .frame(width: proxy.size.width, height: proxy.size.height, alignment: .center)
                                }
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                            } else {
                                Text(label("预览无法解码", "Preview could not be decoded"))
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    }
                } else {
                    ScrollView {
                        supplementBlocks(content: content)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                }
            }
        }
        .accessibilityIdentifier("lumen-inline-preview")
    }

    private func visualCaptions(for visual: PreviewDocument.Visual) -> (visible: String?, accessibility: String) {
        switch visual {
        case .image:
            return (nil, label("图片预览", "Image preview"))
        case .pdf(_, let displayedPage, let isMatchPage):
            let text = isMatchPage
                ? label("命中第 \(displayedPage) 页", "Match on page \(displayedPage)")
                : label("预览第 \(displayedPage) 页（按空格查看完整 PDF）", "Page \(displayedPage) preview (Space for full PDF)")
            return (text, text)
        }
    }

    @ViewBuilder private func fittedBitmap(image: NSImage, size: CGSize, accessibilityCaption: String) -> some View {
        Image(nsImage: image)
            .resizable()
            .interpolation(.high)
            .frame(width: size.width, height: size.height)
            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.12), lineWidth: 0.5)
            )
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(accessibilityCaption))
            .accessibilityIdentifier("lumen-inline-preview-visual")
    }

    @ViewBuilder private func supplementBlocks(content: PreviewDocument) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let text = content.text {
                VStack(alignment: .leading, spacing: 4) {
                    Text(content.isCode ? label("代码预览", "Code preview") : label("文本预览", "Text preview"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(verbatim: text)
                        .font(content.isCode ? .system(size: 11.5, design: .monospaced) : .callout)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityIdentifier("lumen-inline-preview-text")
            }
            if let evidence = content.evidence {
                let body = evidence.context ?? evidence.text
                VStack(alignment: .leading, spacing: 4) {
                    Text(evidence.context != nil
                        ? (evidence.match == .related
                            ? label("相关段落上下文", "Related excerpt context")
                            : label("文字匹配上下文", "Text match context"))
                        : (evidence.match == .related
                            ? label("相关片段", "Related excerpt")
                            : label("文字匹配片段", "Text match excerpt")))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(highlighted(body, evidence: evidence))
                        .font(.callout)
                        .lineSpacing(3)
                        .textSelection(.enabled)
                }
            }
        }
    }

    private func reason(_ error: PreviewFailure) -> String {
        switch error {
        case .notLocal:
            return label("文件尚未保存在本机", "The file is not available locally.")
        case .missing:
            return label("文件已移动、被删除或无法访问", "The file was moved, deleted, or could not be accessed.")
        case .downloadFailed:
            return label("无法从云端同步此文件", "Could not download this file from the cloud.")
        case .invalidContent:
            return label("这个文件无法内嵌预览", "This file does not support inline preview.")
        case .unavailablePage:
            return label("无法定位命中页，请打开原文件", "The match page is unavailable. Open the original file.")
        case .noExcerpt:
            return label("没有可显示的原文片段", "There is no available source excerpt.")
        }
    }

    private func highlighted(_ body: String, evidence: PreviewEvidence) -> AttributedString {
        var attributed = AttributedString(body)
        let needles: [String]
        if evidence.match == .related {
            let trimmed = (evidence.highlight ?? evidence.text)
                .trimmingCharacters(in: CharacterSet(charactersIn: "….").union(.whitespacesAndNewlines))
            needles = trimmed.isEmpty ? [] : [trimmed]
        } else {
            let raw = evidence.highlight ?? ""
            var terms = raw.split(whereSeparator: \.isWhitespace).map(String.init).filter { term in
                let lower = term.lowercased()
                return !lower.isEmpty && !lower.hasPrefix("kind:") && !lower.hasPrefix("path:")
                    && !lower.hasPrefix("ext:") && !term.hasPrefix("/") && !term.hasPrefix("~/")
            }
            if terms.isEmpty && !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                terms = [raw.trimmingCharacters(in: .whitespacesAndNewlines)]
            }
            needles = terms.sorted { $0.count > $1.count }
        }
        for needle in needles {
            var searchStart = body.startIndex
            while searchStart < body.endIndex,
                  let range = body.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive],
                                         range: searchStart..<body.endIndex),
                  !range.isEmpty {
                if let attrRange = Range(range, in: attributed) {
                    attributed[attrRange].backgroundColor = Color.accentColor.opacity(0.22)
                    attributed[attrRange].font = .callout.weight(.semibold)
                }
                searchStart = range.upperBound
            }
        }
        return attributed
    }
}
#endif
