import Foundation
import AppKit
import ApplicationServices
import CryptoKit
import PDFKit
import UniformTypeIdentifiers
import CogletTypes

/// Validated arguments for `screen.document` (`screen-document-args`).
public struct ScreenDocumentArgs: Sendable, Equatable {
    public static let minBytes: UInt64 = 1_024
    public static let maxBytesCap: UInt64 = 65_536
    public static let minPages: UInt64 = 1
    public static let maxPagesCap: UInt64 = 32

    public let maxBytes: UInt64
    public let maxPages: UInt64

    public init(maxBytes: UInt64 = ScreenDocumentArgs.maxBytesCap, maxPages: UInt64 = ScreenDocumentArgs.maxPagesCap) throws {
        guard (Self.minBytes...Self.maxBytesCap).contains(maxBytes),
              (Self.minPages...Self.maxPagesCap).contains(maxPages) else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.maxBytes = maxBytes
        self.maxPages = maxPages
    }

    public init(cborValue: CBORValue) throws {
        let entries = try screenRequireClosedMap(cborValue, required: ["max_bytes", "max_pages"])
        let maxBytes = try screenRequireUnsigned(entries, "max_bytes")
        let maxPages = try screenRequireUnsigned(entries, "max_pages")
        try self.init(maxBytes: maxBytes, maxPages: maxPages)
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("max_bytes", .unsigned(maxBytes)),
            CBORMapEntry("max_pages", .unsigned(maxPages))
        ])
    }
}

/// Validated outcome for `screen.document` (`screen-document-result`).
public struct ScreenDocumentResult: Sendable, Equatable {
    public static let maxMimeBytes = 128
    public static let maxTitleBytes = 256
    public static let maxTextBytes = 65_536
    public static let maxPageCount: UInt64 = 1_000_000

    public let docSHA256: String
    public let mime: String
    public let title: String
    public let pageCount: UInt64
    public let truncated: Bool
    public let text: String

    public init(
        docSHA256: String,
        mime: String,
        title: String,
        pageCount: UInt64,
        truncated: Bool,
        text: String
    ) throws {
        guard screenIsLowerHex(docSHA256, exactLength: 64),
              (1...Self.maxMimeBytes).contains(mime.utf8.count),
              title.utf8.count <= Self.maxTitleBytes,
              pageCount <= Self.maxPageCount,
              text.utf8.count <= Self.maxTextBytes else {
            throw ScreenPerceptionError.invalidArguments
        }
        self.docSHA256 = docSHA256
        self.mime = mime
        self.title = title
        self.pageCount = pageCount
        self.truncated = truncated
        self.text = text
    }

    public init(cborValue: CBORValue) throws {
        let entries = try screenRequireClosedMap(
            cborValue,
            required: ["doc_sha256", "mime", "title", "page_count", "truncated", "text"]
        )
        try self.init(
            docSHA256: try screenRequireText(entries, "doc_sha256"),
            mime: try screenRequireText(entries, "mime"),
            title: try screenRequireText(entries, "title"),
            pageCount: try screenRequireUnsigned(entries, "page_count"),
            truncated: try screenRequireBool(entries, "truncated"),
            text: try screenRequireText(entries, "text")
        )
    }

    public func cborValue() -> CBORValue {
        .map([
            CBORMapEntry("mime", .text(mime)),
            CBORMapEntry("text", .text(text)),
            CBORMapEntry("title", .text(title)),
            CBORMapEntry("truncated", .boolean(truncated)),
            CBORMapEntry("doc_sha256", .text(docSHA256)),
            CBORMapEntry("page_count", .unsigned(pageCount))
        ])
    }
}

/// Snapshot of the frontmost application window's `AXDocument` metadata.
public struct FrontmostDocumentContext: Sendable, Equatable {
    public let documentURL: URL?
    public let windowTitle: String
    public let appBundleID: String
    public let privateWindow: Bool

    public init(
        documentURL: URL?,
        windowTitle: String,
        appBundleID: String,
        privateWindow: Bool = false
    ) {
        self.documentURL = documentURL
        self.windowTitle = windowTitle
        self.appBundleID = appBundleID
        self.privateWindow = privateWindow
    }
}

/// Resolves only the frontmost window's backing `AXDocument` URL. Never walks directories.
public protocol FrontmostDocumentProvider: Sendable {
    func frontmostDocumentContext() async throws -> FrontmostDocumentContext
}

/// Live macOS provider reading `kAXFocusedWindowAttribute` → `kAXDocumentAttribute`
/// from `NSWorkspace.shared.frontmostApplication`.
public struct LiveFrontmostDocumentProvider: FrontmostDocumentProvider, Sendable {
    public init() {}

    public func frontmostDocumentContext() async throws -> FrontmostDocumentContext {
        await MainActor.run {
            guard let frontApp = NSWorkspace.shared.frontmostApplication else {
                return FrontmostDocumentContext(documentURL: nil, windowTitle: "", appBundleID: "", privateWindow: false)
            }
            let pid = frontApp.processIdentifier
            let bundleID = frontApp.bundleIdentifier ?? ""
            let appElement = AXUIElementCreateApplication(pid)

            var focusedWindowRef: CFTypeRef?
            let focusedStatus = AXUIElementCopyAttributeValue(
                appElement,
                kAXFocusedWindowAttribute as CFString,
                &focusedWindowRef
            )
            guard focusedStatus == .success, let focusedWindowRef else {
                return FrontmostDocumentContext(documentURL: nil, windowTitle: "", appBundleID: bundleID, privateWindow: false)
            }
            // AXUIElement is a CFTypeRef; verify type ID before casting.
            guard CFGetTypeID(focusedWindowRef) == AXUIElementGetTypeID() else {
                return FrontmostDocumentContext(documentURL: nil, windowTitle: "", appBundleID: bundleID, privateWindow: false)
            }
            let windowElement = unsafeDowncast(focusedWindowRef, to: AXUIElement.self)

            var titleRef: CFTypeRef?
            let windowTitle: String
            if AXUIElementCopyAttributeValue(windowElement, kAXTitleAttribute as CFString, &titleRef) == .success,
               let titleStr = titleRef as? String {
                windowTitle = titleStr
            } else {
                windowTitle = ""
            }

            var docRef: CFTypeRef?
            var documentURL: URL?
            if AXUIElementCopyAttributeValue(windowElement, kAXDocumentAttribute as CFString, &docRef) == .success {
                if let docString = docRef as? String {
                    documentURL = Self.parseAXDocumentURL(docString)
                } else if let cfURL = docRef as? URL {
                    documentURL = cfURL.isFileURL ? cfURL : nil
                }
            }

            return FrontmostDocumentContext(
                documentURL: documentURL,
                windowTitle: windowTitle,
                appBundleID: bundleID,
                privateWindow: false
            )
        }
    }

    internal static func parseAXDocumentURL(_ raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if trimmed.hasPrefix("file://"), let url = URL(string: trimmed), url.isFileURL {
            return url
        }
        if trimmed.hasPrefix("/") {
            return URL(fileURLWithPath: trimmed)
        }
        return nil
    }
}

/// Separate grant-gated implementation of `screen.document`.
/// Resolves ONLY the frontmost window's single backing `AXDocument` file URL and
/// extracts bounded UTF-8 text (PDF via `PDFKit`, or plain text / Markdown / CSV).
/// Never enumerates or walks Desktop, Documents, Downloads, or any other folder.
public actor ActiveDocumentReader {
    public static let maxPDFFileSizeBytes: UInt64 = 64 * 1024 * 1024

    private var grantEnabled: Bool
    private let provider: any FrontmostDocumentProvider
    private let privateWindowPolicy: PrivateWindowPolicy

    public init(
        isGrantEnabled: Bool = false,
        provider: any FrontmostDocumentProvider = LiveFrontmostDocumentProvider(),
        privateWindowPolicy: PrivateWindowPolicy = .default
    ) {
        self.grantEnabled = isGrantEnabled
        self.provider = provider
        self.privateWindowPolicy = privateWindowPolicy
    }

    public func setGrantEnabled(_ enabled: Bool) {
        grantEnabled = enabled
    }

    public func isGrantEnabled() -> Bool {
        grantEnabled
    }

    /// Executes the `screen.document` action against the frontmost window's backing file.
    public func readDocument(args: ScreenDocumentArgs) async throws -> ScreenDocumentResult {
        guard grantEnabled else {
            throw ScreenPerceptionError.permissionDenied
        }

        let context = try await provider.frontmostDocumentContext()
        if privateWindowPolicy.isPrivate(
            bundleID: context.appBundleID,
            windowTitle: context.windowTitle,
            explicitFlag: context.privateWindow
        ) {
            throw ScreenPerceptionError.permissionDenied
        }

        guard let url = context.documentURL else {
            throw ScreenPerceptionError.notFound
        }

        return try extractDocument(at: url, windowTitle: context.windowTitle, args: args)
    }

    /// Extracts bounded UTF-8 text from a single resolved file URL (never walks directories).
    public func extractDocument(
        at url: URL,
        windowTitle: String? = nil,
        args: ScreenDocumentArgs
    ) throws -> ScreenDocumentResult {
        guard grantEnabled else {
            throw ScreenPerceptionError.permissionDenied
        }
        guard url.isFileURL else {
            throw ScreenPerceptionError.notFound
        }

        let standardized = url.standardizedFileURL
        // Reject directories explicitly; never enumerate folder contents.
        var isDirectory: ObjCBool = false
        let exists = FileManager.default.fileExists(atPath: standardized.path, isDirectory: &isDirectory)
        if !exists {
            // Distinguish permission denial on parent folder vs truly absent file.
            try classifyStatError(at: standardized.path)
            throw ScreenPerceptionError.notFound
        }
        guard !isDirectory.boolValue else {
            throw ScreenPerceptionError.notFound
        }

        let ext = standardized.pathExtension.lowercased()
        let rawTitle = (windowTitle?.isEmpty == false ? windowTitle! : standardized.lastPathComponent)
        let boundedTitle = screenTruncateUTF8(rawTitle, maxBytes: ScreenDocumentResult.maxTitleBytes).text

        if ext == "pdf" {
            return try extractPDF(at: standardized, title: boundedTitle, args: args)
        }
        if let textMime = Self.supportedTextMime(forExtension: ext) {
            return try extractTextFile(at: standardized, mime: textMime, title: boundedTitle, args: args)
        }
        throw ScreenPerceptionError.unsupported
    }

    // MARK: - Extractors

    private func extractPDF(
        at url: URL,
        title: String,
        args: ScreenDocumentArgs
    ) throws -> ScreenDocumentResult {
        let attributes: [FileAttributeKey: Any]
        do {
            attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        } catch {
            throw mapFileError(error)
        }
        if let fileSize = (attributes[.size] as? NSNumber)?.uint64Value, fileSize > Self.maxPDFFileSizeBytes {
            throw ScreenPerceptionError.resourceExhausted
        }

        let pdfData: Data
        do {
            pdfData = try Data(contentsOf: url, options: [.mappedIfSafe])
        } catch {
            throw mapFileError(error)
        }

        guard let document = PDFDocument(data: pdfData) else {
            throw ScreenPerceptionError.unsupported
        }

        let docSHA256 = screenSHA256Hex(pdfData)
        let totalPages = document.pageCount
        let pageLimit = min(totalPages, Int(min(args.maxPages, ScreenDocumentArgs.maxPagesCap)))
        let byteLimit = Int(min(args.maxBytes, ScreenDocumentArgs.maxBytesCap))

        var extracted = ""
        extracted.reserveCapacity(min(byteLimit, 4096))
        var usedBytes = 0
        var byteTruncated = false

        for pageIndex in 0..<pageLimit {
            guard let page = document.page(at: pageIndex), let pageText = page.string, !pageText.isEmpty else {
                continue
            }
            let prefix = extracted.isEmpty ? "" : "\n"
            let piece = prefix + pageText
            let pieceBytes = piece.utf8.count
            if usedBytes + pieceBytes <= byteLimit {
                extracted.append(piece)
                usedBytes += pieceBytes
            } else {
                let remaining = byteLimit - usedBytes
                if remaining > 0 {
                    let slice = screenTruncateUTF8(piece, maxBytes: remaining)
                    extracted.append(slice.text)
                    usedBytes += slice.text.utf8.count
                }
                byteTruncated = true
                break
            }
        }

        let truncated = byteTruncated || (totalPages > pageLimit)
        let boundedPageCount = UInt64(min(max(0, totalPages), Int(ScreenDocumentResult.maxPageCount)))

        return try ScreenDocumentResult(
            docSHA256: docSHA256,
            mime: "application/pdf",
            title: title,
            pageCount: boundedPageCount,
            truncated: truncated,
            text: extracted
        )
    }

    private func extractTextFile(
        at url: URL,
        mime: String,
        title: String,
        args: ScreenDocumentArgs
    ) throws -> ScreenDocumentResult {
        let handle: FileHandle
        do {
            handle = try FileHandle(forReadingFrom: url)
        } catch {
            throw mapFileError(error)
        }
        defer { try? handle.close() }

        let byteLimit = Int(min(args.maxBytes, ScreenDocumentArgs.maxBytesCap))
        var hasher = SHA256()
        var prefixBuffer = Data()
        prefixBuffer.reserveCapacity(byteLimit + 4)
        var totalFileBytes: UInt64 = 0

        let chunkSize = 32_768
        do {
            while let chunk = try handle.read(upToCount: chunkSize), !chunk.isEmpty {
                hasher.update(data: chunk)
                totalFileBytes &+= UInt64(chunk.count)
                if prefixBuffer.count < byteLimit + 4 {
                    let needed = (byteLimit + 4) - prefixBuffer.count
                    prefixBuffer.append(chunk.prefix(needed))
                }
            }
        } catch {
            throw mapFileError(error)
        }

        let docSHA256 = hasher.finalize().map { String(format: "%02x", $0) }.joined()

        let decoded: String
        let byteTruncated: Bool
        if totalFileBytes == 0 {
            decoded = ""
            byteTruncated = false
        } else if prefixBuffer.count <= byteLimit && totalFileBytes <= UInt64(byteLimit) {
            guard let fullText = String(data: prefixBuffer, encoding: .utf8) else {
                throw ScreenPerceptionError.unsupported
            }
            decoded = fullText
            byteTruncated = false
        } else {
            // Slice to at most `byteLimit` bytes and back up off any split multi-byte UTF-8 scalar.
            let rawSlice = prefixBuffer.prefix(byteLimit)
            guard let validText = Self.decodeValidUTF8Prefix(rawSlice) else {
                throw ScreenPerceptionError.unsupported
            }
            decoded = validText
            byteTruncated = true
        }

        let boundedMime = screenTruncateUTF8(mime, maxBytes: ScreenDocumentResult.maxMimeBytes).text
        let pageCount: UInt64 = totalFileBytes == 0 ? 0 : 1

        return try ScreenDocumentResult(
            docSHA256: docSHA256,
            mime: boundedMime.isEmpty ? "text/plain" : boundedMime,
            title: title,
            pageCount: pageCount,
            truncated: byteTruncated,
            text: decoded
        )
    }

    private static func decodeValidUTF8Prefix(_ data: Data) -> String? {
        if let text = String(data: data, encoding: .utf8) {
            return text
        }
        // Trim up to 3 trailing bytes in case the cut landed inside a 2..4-byte UTF-8 sequence.
        for trim in 1...min(3, data.count) {
            let shortened = data.dropLast(trim)
            if let text = String(data: shortened, encoding: .utf8) {
                return text
            }
        }
        return nil
    }

    private static func supportedTextMime(forExtension ext: String) -> String? {
        switch ext {
        case "txt", "text", "log", "rtf":
            return ext == "rtf" ? nil : "text/plain"
        case "md", "markdown", "mdown":
            return "text/markdown"
        case "csv":
            return "text/csv"
        case "tsv":
            return "text/tab-separated-values"
        case "json", "jsonl":
            return "application/json"
        case "yaml", "yml":
            return "text/yaml"
        case "xml":
            return "application/xml"
        case "html", "htm":
            return "text/html"
        case "swift", "rs", "py", "js", "ts", "tsx", "jsx", "c", "h", "cpp", "hpp", "m", "mm", "go", "java", "kt", "sh", "toml", "ini", "cfg", "sql", "css":
            return "text/plain"
        default:
            if !ext.isEmpty, let utType = UTType(filenameExtension: ext), utType.conforms(to: .plainText) {
                return utType.preferredMIMEType ?? "text/plain"
            }
            return nil
        }
    }

    private func classifyStatError(at path: String) throws {
        var st = stat()
        if stat(path, &st) != 0 {
            let err = errno
            if err == EACCES || err == EPERM {
                throw ScreenPerceptionError.permissionDenied
            }
        }
    }

    private func mapFileError(_ error: Swift.Error) -> ScreenPerceptionError {
        let nsError = error as NSError
        if nsError.domain == NSCocoaErrorDomain {
            switch nsError.code {
            case NSFileReadNoPermissionError:
                return .permissionDenied
            case NSFileReadNoSuchFileError:
                return .notFound
            default:
                break
            }
        }
        if nsError.domain == NSPOSIXErrorDomain {
            switch Int32(nsError.code) {
            case EACCES, EPERM:
                return .permissionDenied
            case ENOENT, ENOTDIR:
                return .notFound
            default:
                break
            }
        }
        return .unavailable
    }
}
