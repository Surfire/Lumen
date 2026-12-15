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

private enum SignatureError: LocalizedError {
    case cmsMismatch
    case p256Invalid
    case missingOrUnreachable

    var errorDescription: String? {
        switch self {
        case .cmsMismatch:
            "The release manifest's signature does not match this installation."
        case .p256Invalid:
            "The release manifest's ECDSA signature verification failed."
        case .missingOrUnreachable:
            "The release manifest's ECDSA signature could not be fetched for verification."
        }
    }
}

struct VerifiedEnvelopeResult: Equatable {
    let release: LumenRelease?
    let seq: UInt64
}

private final class P256VerifyContextBox {
    let publicKeyX963: Data
    init(publicKeyX963: Data) {
        self.publicKeyX963 = publicKeyX963
    }
}

private let lumenUpdaterP256VerifyCallback: LumenP256VerifyCallback = { payloadPtr, payloadLen, sigPtr, sigLen, ctx in
    guard let payloadPtr, payloadLen > 0,
          let sigPtr, sigLen > 0,
          let ctx else {
        return false
    }
    let box = Unmanaged<P256VerifyContextBox>.fromOpaque(ctx).takeUnretainedValue()
    guard let publicKey = try? P256.Signing.PublicKey(x963Representation: box.publicKeyX963) else {
        return false
    }
    let payload = Data(bytes: payloadPtr, count: payloadLen)
    let sigBytes = Data(bytes: sigPtr, count: sigLen)
    let signature: P256.Signing.ECDSASignature
    if let raw = try? P256.Signing.ECDSASignature(rawRepresentation: sigBytes) {
        signature = raw
    } else if let der = try? P256.Signing.ECDSASignature(derRepresentation: sigBytes) {
        signature = der
    } else {
        return false
    }
    return publicKey.isValidSignature(signature, for: payload)
}

final class LauncherUpdater: Sendable {
    private static let feed = URL(string: "https://github.com/Surfire/Lumen/releases/latest/download/lumen-update.json.cms")!
    private static let adHocFeed = URL(string: "https://github.com/Surfire/Lumen/releases/latest/download/lumen-update.json")!
    private static let releasesAPI = URL(string: "https://api.github.com/repos/Surfire/Lumen/releases?per_page=10")!
    static let updateSigningPublicKeyBase64 = "BCnxfVqwqDBabQ+UkCd/sHLYGkk2NGVBlyBCzZ8UGrbGymUoaCD/ZFjfieSBeVd7RtxhqT/kz3QxLQjHACZbVuo="
    static let updateSigningPublicKeyX963 = Data(base64Encoded: updateSigningPublicKeyBase64)!
    static let defaultMirrorPrefixes: [String] = [
        "https://gh-proxy.org/",
        "https://ghfast.top/",
        "https://gh-proxy.com/",
        "https://hk.gh-proxy.com/",
    ]
    static let defaultUpdateFeedCDNBases: [String] = [
        "https://fastly.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
        "https://gcore.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
        "https://cdn.jsdelivr.net/gh/Surfire/Lumen@update-feed/",
    ]
    static let prereleaseFeedRawURL =
        "https://raw.githubusercontent.com/Surfire/Lumen/update-feed/macos-prerelease.json"
    private static let manifestByteLimit = 256 * 1024
    private static let signatureByteLimit = 4 * 1024
    private static let mirrorsByteLimit = 64 * 1024
    private static let releasesByteLimit = 1024 * 1024
    private static let directProbeTimeout: TimeInterval = 6
    private static let directArchiveRequestTimeout: TimeInterval = 8
    private static let fallbackMetadataTimeout: TimeInterval = 10
    private static let mirrorArchiveRequestTimeout: TimeInterval = 15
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

    private struct MirrorsManifest: Decodable {
        let version: Int
        let updated_at: String?
        let github_mirrors: [String]
    }

    private let feed: URL
    private let session: URLSession
    private let transport: UpdateTransport
    private let bundle: URL
    private let mirrorFallbackEnabled: Bool
    private let cdnBases: [String]
    private let mirrorPrefixes: [String]
    private let stableMirrorTarget: String
    private let prereleaseAPI: URL
    private let updateSigningPublicKeyX963: Data
    private let seqDefaultsSuiteName: String?

    private static let highestSeenSeqKeyPrefix = "updates.highestSeenSeq.v1."

    var bundleURL: URL { bundle }

    private init(
        feed: URL,
        loopbackOnly: Bool,
        mirrorFallbackEnabled: Bool,
        cdnBases: [String] = LauncherUpdater.defaultUpdateFeedCDNBases,
        mirrorPrefixes: [String] = LauncherUpdater.defaultMirrorPrefixes,
        stableMirrorTarget: String = LauncherUpdater.adHocFeed.absoluteString,
        prereleaseAPI: URL = LauncherUpdater.releasesAPI,
        updateSigningPublicKeyX963: Data = LauncherUpdater.updateSigningPublicKeyX963,
        seqDefaultsSuiteName: String? = nil
    ) {
        self.feed = feed
        self.mirrorFallbackEnabled = mirrorFallbackEnabled
        self.cdnBases = cdnBases
        self.mirrorPrefixes = mirrorPrefixes
        self.stableMirrorTarget = stableMirrorTarget
        self.prereleaseAPI = prereleaseAPI
        self.updateSigningPublicKeyX963 = updateSigningPublicKeyX963
        self.seqDefaultsSuiteName = seqDefaultsSuiteName
        transport = UpdateTransport(loopbackOnly: loopbackOnly)
        let config = URLSessionConfiguration.default
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.timeoutIntervalForRequest = 30
        config.timeoutIntervalForResource = 300
        session = URLSession(configuration: config, delegate: transport, delegateQueue: nil)
        bundle = Bundle.main.bundleURL
    }

    #if LUMEN_SMOKE
    struct SmokeMirrorConfig: Sendable {
        let cdnBases: [String]
        let mirrorPrefixes: [String]
        let stableMirrorTarget: String?
        let prereleaseAPI: URL?
        let publicKeyX963: Data?

        init(
            cdnBases: [String] = [],
            mirrorPrefixes: [String] = [],
            stableMirrorTarget: String? = nil,
            prereleaseAPI: URL? = nil,
            publicKeyX963: Data? = nil
        ) {
            self.cdnBases = cdnBases
            self.mirrorPrefixes = mirrorPrefixes
            self.stableMirrorTarget = stableMirrorTarget
            self.prereleaseAPI = prereleaseAPI
            self.publicKeyX963 = publicKeyX963
        }
    }

    convenience init(smokeFeed: URL? = nil, smokeMirrors: SmokeMirrorConfig? = nil, seqDefaultsSuiteName: String? = nil) {
        let isLoopback = smokeFeed != nil
        let effectiveFeed = smokeFeed ?? Self.feed
        self.init(
            feed: effectiveFeed,
            loopbackOnly: isLoopback,
            mirrorFallbackEnabled: !isLoopback || smokeMirrors != nil,
            cdnBases: smokeMirrors?.cdnBases ?? Self.defaultUpdateFeedCDNBases,
            mirrorPrefixes: smokeMirrors?.mirrorPrefixes ?? Self.defaultMirrorPrefixes,
            stableMirrorTarget: smokeMirrors?.stableMirrorTarget
                ?? (effectiveFeed == Self.feed ? Self.adHocFeed.absoluteString : effectiveFeed.absoluteString),
            prereleaseAPI: smokeMirrors?.prereleaseAPI ?? Self.releasesAPI,
            updateSigningPublicKeyX963: smokeMirrors?.publicKeyX963 ?? Self.updateSigningPublicKeyX963,
            seqDefaultsSuiteName: seqDefaultsSuiteName ?? (isLoopback ? "io.github.surfire.lumen.smoke-seq.\(UUID().uuidString)" : nil)
        )
    }
    #else
    convenience init() {
        self.init(feed: Self.feed, loopbackOnly: false, mirrorFallbackEnabled: true)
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

    static func verifyUpdateSignature(
        payload: Data,
        signatureBase64: String,
        publicKeyX963: Data = updateSigningPublicKeyX963
    ) -> Bool {
        guard !payload.isEmpty,
              let publicKey = try? P256.Signing.PublicKey(x963Representation: publicKeyX963) else {
            return false
        }
        let trimmed = signatureBase64.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              trimmed.utf8.allSatisfy({ byte in
                  (byte >= 0x41 && byte <= 0x5A)
                      || (byte >= 0x61 && byte <= 0x7A)
                      || (byte >= 0x30 && byte <= 0x39)
                      || byte == 0x2B
                      || byte == 0x2F
                      || byte == 0x3D
                      || byte == 0x0A
                      || byte == 0x0D
              }) else {
            return false
        }
        let compact = trimmed
            .replacingOccurrences(of: "\r", with: "")
            .replacingOccurrences(of: "\n", with: "")
        guard let signatureBytes = Data(base64Encoded: compact) else {
            return false
        }
        let signature: P256.Signing.ECDSASignature
        if let raw = try? P256.Signing.ECDSASignature(rawRepresentation: signatureBytes) {
            signature = raw
        } else if let der = try? P256.Signing.ECDSASignature(derRepresentation: signatureBytes) {
            signature = der
        } else {
            return false
        }
        return publicKey.isValidSignature(signature, for: payload)
    }

    static func validatedMirrorPrefix(_ raw: String, transport: UpdateTransport) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let components = URLComponents(string: trimmed),
              components.user == nil,
              components.password == nil,
              components.query == nil,
              components.fragment == nil,
              let url = components.url,
              transport.allows(url) else {
            return nil
        }
        let absolute = url.absoluteString
        return absolute.hasSuffix("/") ? absolute : absolute + "/"
    }

    static func parseMirrorsManifest(_ data: Data, transport: UpdateTransport) -> [String]? {
        guard let manifest = try? JSONDecoder().decode(MirrorsManifest.self, from: data),
              manifest.version == 1 else {
            return nil
        }
        var prefixes: [String] = []
        var seen = Set<String>()
        for raw in manifest.github_mirrors {
            if let valid = validatedMirrorPrefix(raw, transport: transport),
               seen.insert(valid).inserted {
                prefixes.append(valid)
            }
        }
        return prefixes.isEmpty ? nil : prefixes
    }

    private func seqDefaults() -> UserDefaults {
        if let suite = seqDefaultsSuiteName, let custom = UserDefaults(suiteName: suite) {
            return custom
        }
        return .standard
    }

    func highestSeenSeq(for channel: UpdateChannel) -> UInt64 {
        let key = Self.highestSeenSeqKeyPrefix + channel.rawValue
        let defaults = seqDefaults()
        if let num = defaults.object(forKey: key) as? NSNumber {
            return num.uint64Value
        }
        return 0
    }

    private func recordHighestSeenSeq(_ seq: UInt64, for channel: UpdateChannel) {
        guard seq > 0 else { return }
        let key = Self.highestSeenSeqKeyPrefix + channel.rawValue
        let defaults = seqDefaults()
        let current = (defaults.object(forKey: key) as? NSNumber)?.uint64Value ?? 0
        if seq > current {
            defaults.set(NSNumber(value: seq), forKey: key)
        }
    }

    static func isSignedEnvelopePayload(_ data: Data) -> Bool {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return false
        }
        return obj["payload_b64"] is String && obj["sig_p256_b64"] is String
    }

    static func verifySignedEnvelope(
        _ envelopeData: Data,
        channel: UpdateChannel = .stable,
        lastAcceptedSeq: UInt64 = 0,
        currentVersion: String? = nil,
        currentBuild: String? = nil,
        publicKeyX963: Data = updateSigningPublicKeyX963,
        allowLoopback: Bool = false
    ) throws -> VerifiedEnvelopeResult {
        guard let envelopeString = String(data: envelopeData, encoding: .utf8) else {
            throw UpdateError("Invalid signed update envelope UTF-8.")
        }
        let info = Bundle.main.infoDictionary ?? [:]
        guard let resolvedVersion = currentVersion ?? (info["CFBundleShortVersionString"] as? String),
              let resolvedBuild = currentBuild ?? (info["CFBundleVersion"] as? String) else {
            throw UpdateError("Cannot determine current application version.")
        }

        struct AntiRollbackStatePayload: Encodable {
            let current_version: String
            let current_build: String
            let installed_sha256: String?
            let last_accepted_seq: UInt64
            let channel: String
            let expected_platform: String
            let allow_loopback_urls: Bool
        }
        struct VerifyRequest: Encodable {
            let envelope: String
            let state: AntiRollbackStatePayload
        }
        struct DecodedUpdatePayload: Decodable {
            let version: String
            let build: String
            let seq: UInt64
            let url: String
            let sha256: String
            let notes: String
        }
        struct AvailableDecision: Decodable {
            let payload: DecodedUpdatePayload
        }
        struct UpToDateDecision: Decodable {
            let seq: UInt64
        }
        struct DecisionContainer: Decodable {
            let Available: AvailableDecision?
            let UpToDate: UpToDateDecision?
        }
        struct FfiEnvelope: Decodable {
            let result: DecisionContainer?
            let error: String?
        }

        let request = VerifyRequest(
            envelope: envelopeString,
            state: AntiRollbackStatePayload(
                current_version: resolvedVersion,
                current_build: resolvedBuild,
                installed_sha256: nil,
                last_accepted_seq: lastAcceptedSeq,
                channel: channel.rawValue,
                expected_platform: "macos",
                allow_loopback_urls: allowLoopback
            )
        )
        var reqBytes = try JSONEncoder().encode(request)
        reqBytes.append(0)

        let ctxBox = P256VerifyContextBox(publicKeyX963: publicKeyX963)
        let replyPtr: UnsafeMutablePointer<CChar>? = withExtendedLifetime(ctxBox) {
            let rawCtx = Unmanaged.passUnretained(ctxBox).toOpaque()
            return reqBytes.withUnsafeBytes { buf in
                lumen_domain_update_verify_json(
                    buf.bindMemory(to: CChar.self).baseAddress,
                    lumenUpdaterP256VerifyCallback,
                    rawCtx
                )
            }
        }
        guard let replyPtr else {
            throw UpdateError("Null response from signed update verifier.")
        }
        defer { lumen_string_free(replyPtr) }
        let replyData = Data(bytesNoCopy: replyPtr, count: strlen(replyPtr), deallocator: .none)
        let decoded = try JSONDecoder().decode(FfiEnvelope.self, from: replyData)
        if let err = decoded.error {
            let lower = err.lowercased()
            if lower.contains("signature") || lower.contains("p-256") || lower.contains("p256") || lower.contains("sig_p256_b64") {
                throw SignatureError.p256Invalid
            }
            throw UpdateError(err)
        }
        guard let decision = decoded.result else {
            throw UpdateError("Missing signed update verification decision.")
        }
        if let available = decision.Available {
            guard let releaseURL = URL(string: available.payload.url) else {
                throw UpdateError("Invalid release download URL in signed envelope.")
            }
            let release = LumenRelease(
                version: available.payload.version,
                build: available.payload.build,
                url: releaseURL,
                sha256: available.payload.sha256,
                notes: available.payload.notes
            )
            return VerifiedEnvelopeResult(release: release, seq: available.payload.seq)
        }
        if let upToDate = decision.UpToDate {
            return VerifiedEnvelopeResult(release: nil, seq: upToDate.seq)
        }
        throw UpdateError("Unrecognized signed update verification decision.")
    }

    private func verifyAndRecordSignedEnvelope(
        _ envelopeData: Data,
        channel: UpdateChannel,
        requirePinnedReleaseURL: Bool
    ) throws -> LumenRelease? {
        let verified = try Self.verifySignedEnvelope(
            envelopeData,
            channel: channel,
            lastAcceptedSeq: highestSeenSeq(for: channel),
            publicKeyX963: updateSigningPublicKeyX963,
            allowLoopback: transport.loopbackOnly
        )
        if let release = verified.release {
            guard transport.allows(release.url) else {
                throw UpdateError("Invalid release manifest.")
            }
            if requirePinnedReleaseURL && !isPinnedCommunityReleaseURL(release.url) {
                throw UpdateError("Release download URL must point to official GitHub Releases.")
            }
        }
        recordHighestSeenSeq(verified.seq, for: channel)
        return verified.release
    }

    func check(from url: URL? = nil, channel: UpdateChannel = .stable, timeout: TimeInterval? = nil) async throws -> LumenRelease? {
        let (_, certificate) = try runningIdentity()
        let cms = try await downloadBytes(
            url ?? feed,
            limit: Self.manifestByteLimit,
            message: "Invalid release manifest size.",
            timeout: timeout
        )
        let content = try Self.signedContent(cms, certificate)
        if Self.isSignedEnvelopePayload(content) {
            return try verifyAndRecordSignedEnvelope(content, channel: channel, requirePinnedReleaseURL: false)
        }
        return try Self.parseAndCompareManifest(content, transport: transport, channel: channel)
    }

    struct AdHocCheckOutcome: Equatable {
        let release: LumenRelease?
        let signatureVerified: Bool
    }

    func checkAdHoc(from url: URL? = nil, channel: UpdateChannel = .stable, timeout: TimeInterval? = nil) async throws -> LumenRelease? {
        try await checkAdHocDetailed(from: url, channel: channel, timeout: timeout).release
    }

    func checkAdHocDetailed(
        from url: URL? = nil,
        channel: UpdateChannel = .stable,
        timeout: TimeInterval? = nil
    ) async throws -> AdHocCheckOutcome {
        let manifestURL = url ?? Self.adHocFeed
        let payload = try await downloadBytes(
            manifestURL,
            limit: Self.manifestByteLimit,
            message: "Invalid release manifest size.",
            timeout: timeout
        )
        // Prefer atomic SignedUpdateEnvelope verified via Rust anti-rollback domain bridge.
        if Self.isSignedEnvelopePayload(payload) {
            let release = try verifyAndRecordSignedEnvelope(
                payload,
                channel: channel,
                requirePinnedReleaseURL: !transport.loopbackOnly
            )
            return AdHocCheckOutcome(release: release, signatureVerified: true)
        }

        // Legacy flat manifest: verify detached ECDSA P-256 `.sig`.
        // On non-loopback production URLs, a missing `.sig` (404) never grants `signatureVerified`
        // (blocking in-place auto-install), and a network error fetching `.sig` fails closed rather
        // than silently downgrading to unsigned verification.
        var signatureVerified = false
        if let sigURL = URL(string: manifestURL.absoluteString + ".sig") {
            do {
                let sigData = try await downloadBytes(
                    sigURL,
                    limit: Self.signatureByteLimit,
                    message: "Invalid release signature size.",
                    timeout: timeout ?? Self.directProbeTimeout
                )
                guard let signatureBase64 = String(data: sigData, encoding: .utf8),
                      Self.verifyUpdateSignature(
                          payload: payload,
                          signatureBase64: signatureBase64,
                          publicKeyX963: updateSigningPublicKeyX963
                      ) else {
                    throw SignatureError.p256Invalid
                }
                signatureVerified = true
            } catch DownloadError.notFound {
                // Legacy releases without a published `.sig` may still inform the user,
                // but `signatureVerified` remains `false` so production builds cannot install in-place.
                signatureVerified = false
            } catch let error as SignatureError {
                throw error
            } catch {
                if !transport.loopbackOnly {
                    throw SignatureError.missingOrUnreachable
                }
                signatureVerified = false
            }
        }
        let release = try Self.parseAndCompareManifest(payload, transport: transport, channel: channel)
        return AdHocCheckOutcome(release: release, signatureVerified: signatureVerified)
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

    private func fetchSignedPayload(
        payloadURL: URL,
        signatureURL: URL,
        limit: Int,
        sizeErrorMessage: String,
        timeout: TimeInterval
    ) async throws -> Data {
        let payload = try await downloadBytes(
            payloadURL,
            limit: limit,
            message: sizeErrorMessage,
            timeout: timeout
        )
        let signatureData = try await downloadBytes(
            signatureURL,
            limit: Self.signatureByteLimit,
            message: "Invalid release signature size.",
            timeout: timeout
        )
        guard let signatureBase64 = String(data: signatureData, encoding: .utf8),
              Self.verifyUpdateSignature(
                  payload: payload,
                  signatureBase64: signatureBase64,
                  publicKeyX963: updateSigningPublicKeyX963
              ) else {
            throw SignatureError.p256Invalid
        }
        return payload
    }

    private func fetchVerifiedManifest(
        manifestURL: URL,
        signatureURL: URL,
        channel: UpdateChannel
    ) async throws -> LumenRelease? {
        let payload = try await downloadBytes(
            manifestURL,
            limit: Self.manifestByteLimit,
            message: "Invalid release manifest size.",
            timeout: Self.fallbackMetadataTimeout
        )
        if Self.isSignedEnvelopePayload(payload) {
            return try verifyAndRecordSignedEnvelope(
                payload,
                channel: channel,
                requirePinnedReleaseURL: true
            )
        }
        let signatureData = try await downloadBytes(
            signatureURL,
            limit: Self.signatureByteLimit,
            message: "Invalid release signature size.",
            timeout: Self.fallbackMetadataTimeout
        )
        guard let signatureBase64 = String(data: signatureData, encoding: .utf8),
              Self.verifyUpdateSignature(
                  payload: payload,
                  signatureBase64: signatureBase64,
                  publicKeyX963: updateSigningPublicKeyX963
              ) else {
            throw SignatureError.p256Invalid
        }
        let decoded = try JSONDecoder().decode(LumenRelease.self, from: payload)
        guard isPinnedCommunityReleaseURL(decoded.url) else {
            throw UpdateError("Release download URL must point to official GitHub Releases.")
        }
        return try Self.parseAndCompareManifest(payload, transport: transport, channel: channel)
    }

    private func checkStableFallback(isReleaseSigned: Bool) async throws -> UpdateCheckResult {
        var signatureFailure: Error?
        var lastError: Error?

        for rawBase in cdnBases {
            guard let base = Self.validatedMirrorPrefix(rawBase, transport: transport),
                  let manifestURL = URL(string: base + "macos-stable.json"),
                  let signatureURL = URL(string: base + "macos-stable.json.sig") else {
                continue
            }
            do {
                let found = try await fetchVerifiedManifest(
                    manifestURL: manifestURL,
                    signatureURL: signatureURL,
                    channel: .stable
                )
                return UpdateCheckResult(release: found, installableInPlace: !isReleaseSigned)
            } catch let error as SignatureError {
                signatureFailure = error
                lastError = error
            } catch {
                lastError = error
            }
        }

        let resolvedPrefixes = await resolveMirrorPrefixes()
        for prefix in resolvedPrefixes {
            guard let manifestURL = URL(string: prefix + stableMirrorTarget),
                  let signatureURL = URL(string: prefix + stableMirrorTarget + ".sig") else {
                continue
            }
            do {
                let found = try await fetchVerifiedManifest(
                    manifestURL: manifestURL,
                    signatureURL: signatureURL,
                    channel: .stable
                )
                return UpdateCheckResult(release: found, installableInPlace: !isReleaseSigned)
            } catch let error as SignatureError {
                signatureFailure = error
                lastError = error
            } catch {
                lastError = error
            }
        }

        throw signatureFailure ?? lastError ?? DownloadError.message("The update server did not return a download.")
    }

    private func checkPrereleaseFallback(isReleaseSigned: Bool) async throws -> UpdateCheckResult {
        var signatureFailure: Error?
        var lastError: Error?

        for rawBase in cdnBases {
            guard let base = Self.validatedMirrorPrefix(rawBase, transport: transport),
                  let manifestURL = URL(string: base + "macos-prerelease.json"),
                  let signatureURL = URL(string: base + "macos-prerelease.json.sig") else {
                continue
            }
            do {
                let found = try await fetchVerifiedManifest(
                    manifestURL: manifestURL,
                    signatureURL: signatureURL,
                    channel: .prerelease
                )
                // Release-signed builds still enforce designated bundle signature verification
                // (`Self.verify(staged, requirement, release)`) before atomic swap in `installRelease`.
                return UpdateCheckResult(release: found, installableInPlace: true)
            } catch let error as SignatureError {
                signatureFailure = error
                lastError = error
            } catch {
                lastError = error
            }
        }

        let resolvedPrefixes = await resolveMirrorPrefixes()
        for prefix in resolvedPrefixes {
            guard let manifestURL = URL(string: prefix + Self.prereleaseFeedRawURL),
                  let signatureURL = URL(string: prefix + Self.prereleaseFeedRawURL + ".sig") else {
                continue
            }
            do {
                let found = try await fetchVerifiedManifest(
                    manifestURL: manifestURL,
                    signatureURL: signatureURL,
                    channel: .prerelease
                )
                return UpdateCheckResult(release: found, installableInPlace: true)
            } catch let error as SignatureError {
                signatureFailure = error
                lastError = error
            } catch {
                lastError = error
            }
        }

        throw signatureFailure ?? lastError ?? DownloadError.message("The update server did not return a download.")
    }

    func checkForUpdates(channel: UpdateChannel = .stable) async throws -> UpdateCheckResult {
        if channel == .prerelease, mirrorFallbackEnabled {
            return try await checkForPrereleaseUpdates()
        }
        let directTimeout: TimeInterval? = mirrorFallbackEnabled ? Self.directProbeTimeout : nil
        switch runningSigningMode() {
        case .releaseSigned:
            do {
                let found = try await check(channel: channel, timeout: directTimeout)
                return UpdateCheckResult(release: found, installableInPlace: true)
            } catch SignatureError.cmsMismatch {
                throw SignatureError.cmsMismatch
            } catch DownloadError.notFound {
                guard let fallback = adHocFallbackFeed else {
                    if mirrorFallbackEnabled {
                        return try await checkStableFallback(isReleaseSigned: true)
                    }
                    throw DownloadError.notFound
                }
                do {
                    return UpdateCheckResult(
                        release: try await checkAdHoc(from: fallback, channel: channel, timeout: directTimeout),
                        installableInPlace: false
                    )
                } catch {
                    guard mirrorFallbackEnabled else { throw error }
                    return try await checkStableFallback(isReleaseSigned: true)
                }
            } catch {
                guard mirrorFallbackEnabled else { throw error }
                return try await checkStableFallback(isReleaseSigned: true)
            }
        case .localSigner, .adHoc:
            let manifestURL = adHocFallbackFeed ?? (feed.pathExtension == "json" ? feed : Self.adHocFeed)
            do {
                let outcome = try await checkAdHocDetailed(from: manifestURL, channel: channel, timeout: directTimeout)
                let signatureAllowed = outcome.signatureVerified || transport.loopbackOnly
                let canInstall = signatureAllowed
                    && isPinnedCommunityReleaseURL(manifestURL)
                    && (outcome.release.map { isPinnedCommunityReleaseURL($0.url) } ?? true)
                return UpdateCheckResult(release: outcome.release, installableInPlace: canInstall)
            } catch SignatureError.p256Invalid {
                throw SignatureError.p256Invalid
            } catch SignatureError.cmsMismatch {
                throw SignatureError.cmsMismatch
            } catch {
                guard mirrorFallbackEnabled else { throw error }
                return try await checkStableFallback(isReleaseSigned: false)
            }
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
        do {
            let releasesData = try await downloadBytes(
                prereleaseAPI,
                limit: Self.releasesByteLimit,
                message: "Invalid release feed size.",
                headers: headers,
                timeout: Self.directProbeTimeout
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
                let found = try await check(from: manifestURL, channel: .prerelease, timeout: Self.directProbeTimeout)
                return UpdateCheckResult(release: found, installableInPlace: true)
            }
            let outcome = try await checkAdHocDetailed(from: manifestURL, channel: .prerelease, timeout: Self.directProbeTimeout)
            if isRelease {
                return UpdateCheckResult(release: outcome.release, installableInPlace: false)
            }
            let signatureAllowed = outcome.signatureVerified || transport.loopbackOnly
            let canInstall = signatureAllowed
                && isPinnedCommunityReleaseURL(manifestURL)
                && (outcome.release.map { isPinnedCommunityReleaseURL($0.url) } ?? true)
            return UpdateCheckResult(release: outcome.release, installableInPlace: canInstall)
        } catch SignatureError.p256Invalid {
            throw SignatureError.p256Invalid
        } catch SignatureError.cmsMismatch {
            throw SignatureError.cmsMismatch
        } catch {
            guard mirrorFallbackEnabled else { throw error }
            return try await checkPrereleaseFallback(isReleaseSigned: isRelease)
        }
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
        headers: [String: String] = [:],
        timeout: TimeInterval? = nil
    ) async throws -> Data {
        var request = URLRequest(url: url)
        if let timeout {
            request.timeoutInterval = timeout
        }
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

    private func resolveMirrorPrefixes() async -> [String] {
        for rawBase in cdnBases {
            guard let base = Self.validatedMirrorPrefix(rawBase, transport: transport),
                  let mirrorsURL = URL(string: base + "mirrors.json"),
                  let sigURL = URL(string: base + "mirrors.json.sig") else {
                continue
            }
            if let payload = try? await fetchSignedPayload(
                payloadURL: mirrorsURL,
                signatureURL: sigURL,
                limit: Self.mirrorsByteLimit,
                sizeErrorMessage: "Invalid mirrors manifest size.",
                timeout: Self.directProbeTimeout
            ),
               let parsed = Self.parseMirrorsManifest(payload, transport: transport),
               !parsed.isEmpty {
                return parsed
            }
        }
        var fallback: [String] = []
        var seen = Set<String>()
        for raw in mirrorPrefixes {
            if let valid = Self.validatedMirrorPrefix(raw, transport: transport),
               seen.insert(valid).inserted {
                fallback.append(valid)
            }
        }
        return fallback
    }

    private func downloadVerifiedArchive(for release: LumenRelease) async throws -> URL {
        let expectedSHA = release.sha256.lowercased()
        let directTimeout: TimeInterval? = mirrorFallbackEnabled ? Self.directArchiveRequestTimeout : nil
        do {
            let archive = try await download(release.url, timeout: directTimeout)
            if try Self.digest(archive) == expectedSHA {
                return archive
            }
            try? FileManager.default.removeItem(at: archive)
            throw UpdateError("The download's SHA-256 does not match the signed manifest.")
        } catch let directError {
            if let updateError = directError as? UpdateError,
               updateError.errorDescription == "The download's SHA-256 does not match the signed manifest." {
                throw directError
            }
            guard mirrorFallbackEnabled && isPinnedCommunityReleaseURL(release.url) else {
                throw directError
            }

            let prefixes = await resolveMirrorPrefixes()
            var shaMismatchError: Error?
            var lastError: Error?

            for prefix in prefixes {
                guard let mirrorURL = URL(string: prefix + release.url.absoluteString),
                      transport.allows(mirrorURL) else {
                    continue
                }
                do {
                    let archive = try await download(mirrorURL, timeout: Self.mirrorArchiveRequestTimeout)
                    if try Self.digest(archive) == expectedSHA {
                        return archive
                    }
                    try? FileManager.default.removeItem(at: archive)
                    shaMismatchError = UpdateError("The download's SHA-256 does not match the signed manifest.")
                } catch {
                    lastError = error
                }
            }

            throw shaMismatchError ?? lastError ?? directError
        }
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

        let archive = try await downloadVerifiedArchive(for: release)
        defer { try? FileManager.default.removeItem(at: archive) }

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

    private func download(_ url: URL, timeout: TimeInterval? = nil) async throws -> URL {
        var request = URLRequest(url: url)
        if let timeout {
            request.timeoutInterval = timeout
        }
        return try await download(request)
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
            throw SignatureError.cmsMismatch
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
                LauncherDiagnostics.shared.record(level: "ERROR", component: "updater", message: error.localizedDescription)
                if userInitiated { self.error = error.localizedDescription }
            }
        }
    }
}
