import AppKit
import PDFKit
import SoftmaxCore
import SwiftUI

/// PDFKit owns only an in-memory, bounded local snapshot. It never saves annotations.
@MainActor final class PDFSurfaceSession: NSObject, ObservableObject, PDFViewDelegate, DisplayPreparedPDF {
    let view = PDFView()
    @Published private(set) var document: PDFDocument?
    @Published private(set) var page = 1
    @Published private(set) var selection = ""
    @Published private(set) var error: String?
    @Published private(set) var sidebar: DisplayPDFUpdate.Sidebar = .none
    @Published private(set) var matches = 0
    @Published private(set) var truncated = false
    private var callouts: [(PDFPage, PDFAnnotation)] = []
    private var released = false
    enum SearchOutcome: Equatable {
        case idle
        case pending
        case completed(matches: Int, truncated: Bool)

        var status: String? {
            switch self {
            case .idle: return nil
            case .pending: return "Searching…"
            case .completed(let matches, let truncated):
                if matches == 0 && !truncated { return "No matches" }
                return "\(matches) matches\(truncated ? " (search limit reached)" : "")"
            }
        }
    }
    @Published private(set) var searchOutcome: SearchOutcome = .idle
    var searching: Bool { searchOutcome == .pending }
    private var searchData: Data?
    private let worker: PDFSearchWorker
    private var cancellation: PDFSearchWorker.Cancellation?
    private var generation = UUID()
    private var navigateToMatch = false
    private var waiters: [CheckedContinuation<DisplayPDFState?, Never>] = []
    struct Entry: Identifiable {
        let id: Int
        let title: String
        let page: Int
    }
    private(set) var outline: [Entry] = []

    static func prepare(url: URL, policy: DisplayURLPolicy, worker: PDFSearchWorker = PDFSearchWorker(),
                        preparation: PDFPreparationWorker = PDFPreparationWorker()) async throws -> PDFSurfaceSession {
        let snapshot = try await preparation.prepare(url: url, policy: policy)
        try Task.checkCancellation()
        return PDFSurfaceSession(snapshot: snapshot, worker: worker)
    }

    init(snapshot: PDFPreparationWorker.Snapshot, worker: PDFSearchWorker = PDFSearchWorker()) {
        self.worker = worker
        super.init()
        view.autoScales = true
        view.displayMode = .singlePageContinuous
        view.delegate = self
        view.setAccessibilityLabel("PDF document")
        do {
            let data = try DisplayPDFFile.read(url, policy: policy)
            guard let document = PDFDocument(data: data), !document.isLocked, !document.isEncrypted,
                  (1...2000).contains(document.pageCount) else { throw DisplaySurfaceError.invalidPDF }
            // PDFKit link/widget actions are not part of this viewer. Strip them from
            // the private snapshot, including remote/file links and submit actions.
            for index in 0..<document.pageCount {
                guard let page = document.page(at: index) else { continue }
                for annotation in page.annotations where annotation.type == "Link" || annotation.type == "Widget" {
                    page.removeAnnotation(annotation)
                }
            }
            searchData = data
            self.document = document
            view.document = document
            func visit(_ node: PDFOutline, depth: Int) {
                guard depth < 16, outline.count < 500 else { return }
                if let destination = node.destination, let page = destination.page {
                    let index = document.index(for: page)
                    if index < document.pageCount {
                        outline.append(Entry(id: outline.count, title: String((node.label ?? "Page \(index + 1)").prefix(200)), page: index + 1))
                    }
                }
                for index in 0..<min(node.numberOfChildren, 500) {
                    if let child = node.child(at: index) { visit(child, depth: depth + 1) }
                }
            }
            if let root = document.outlineRoot { visit(root, depth: 0) }
        } catch { self.error = "This PDF could not be opened. Choose an admitted local PDF up to 32 MiB and 2000 pages." }
        NotificationCenter.default.addObserver(self, selector: #selector(changed), name: .PDFViewPageChanged, object: view)
        NotificationCenter.default.addObserver(self, selector: #selector(changed), name: .PDFViewSelectionChanged, object: view)
    }

    // Never open a remote destination or a second document via a PDF action.
    nonisolated func pdfViewOpenPDF(_ sender: PDFView, forRemoteGoToAction action: PDFActionRemoteGoTo) {}
    nonisolated func pdfViewWillClick(onLink sender: PDFView, with url: URL) {}

    @objc private func changed() {
        guard !released, let document else { return }
        if let current = view.currentPage { page = document.index(for: current) + 1 }
        let text = view.currentSelection?.string ?? ""
        selection = String(decoding: text.utf8.prefix(4096), as: UTF8.self)
        // A cut multibyte scalar may grow on replacement; keep the reported byte cap exact.
        while selection.utf8.count > 4096 { selection.removeLast() }
    }
    func snapshot() -> DisplayPDFState? {
        guard !released, let document else { return nil }
        changed()
        return DisplayPDFState(page: page, pages: document.pageCount, selection: selection,
                               matches: matches, truncated: truncated)
    }
    func apply(_ update: DisplayPDFUpdate) -> DisplayPDFState? {
        guard !released, let document, (try? update.validate()) != nil,
              update.page.map({ $0 <= document.pageCount }) ?? true else { return nil }
        if let query = update.search {
            retireSearch()
            clearHighlights()
            if !query.isEmpty, let data = searchData {
                searchOutcome = .pending
                navigateToMatch = update.page == nil
                let token = PDFSearchWorker.Cancellation()
                cancellation = token
                let current = generation
                worker.submit(.init(data: data, query: query, cancellation: token) { [weak self] result in
                    Task { @MainActor [weak self] in
                        guard let self, !self.released, self.generation == current,
                              !token.isCancelled else { return }
                        self.install(result, update: update)
                    }
                })
            }
        }
        if let requested = update.page, let target = document.page(at: requested - 1) {
            navigateToMatch = false; view.go(to: target)
        }
        if let sidebar = update.sidebar { self.sidebar = sidebar }
        return snapshot()
    }
    /// Tool callers await the final state; local UI can continue navigating/clearing.
    func finishSearch() async -> DisplayPDFState? {
        guard !released else { return nil }
        if !searching { return snapshot() }
        return await withCheckedContinuation { waiters.append($0) }
    }
    private func retireSearch() {
        generation = UUID()
        cancellation?.cancel(); cancellation = nil
        searchOutcome = .idle
        let retired = waiters; waiters = []
        for waiter in retired { waiter.resume(returning: nil) }
    }
    private func install(_ result: PDFSearchWorker.Result, update: DisplayPDFUpdate) {
        guard let document else { return }
        var highlights: [PDFSelection] = []
        for hit in result.hits {
            guard let page = document.page(at: hit.page), let selection = page.selection(for: hit.range) else { continue }
            selection.color = .systemYellow
            highlights.append(selection)
            if let message = update.callout {
                let annotation = PDFAnnotation(bounds: selection.bounds(for: page), forType: .text, withProperties: nil)
                annotation.contents = message; annotation.color = .systemOrange
                page.addAnnotation(annotation); callouts.append((page, annotation))
            }
        }
        matches = highlights.count; truncated = result.truncated
        view.highlightedSelections = highlights
        if navigateToMatch, let first = highlights.first { view.go(to: first) }
        searchOutcome = .completed(matches: matches, truncated: truncated); cancellation = nil
        let completed = waiters; waiters = []
        let state = snapshot()
        for waiter in completed { waiter.resume(returning: state) }
    }
    private func clearHighlights() {
        view.highlightedSelections = nil
        for (page, annotation) in callouts { page.removeAnnotation(annotation) }
        callouts.removeAll(); matches = 0; truncated = false
    }
    // Avoid NSObject's unavailable manual-reference-counting release selector.
    func dispose() {
        guard !released else { return }
        released = true
        retireSearch(); searchData = nil
        NotificationCenter.default.removeObserver(self)
        clearHighlights()
        view.clearSelection(); view.delegate = nil; view.document = nil
        document = nil; outline = []; selection = ""
    }
}

struct PDFSurfaceView: View {
    @ObservedObject var session: PDFSurfaceSession
    @State private var jump = "1"
    @State private var query = ""
    @State private var navigationError = false
    @Environment(\.softmaxTextScale) private var scale
    var body: some View {
        VStack(spacing: 0) {
            if let error = session.error {
                Text(error).modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true).padding()
            } else {
                // Vertically arranged controls remain usable at minimum width / largest text.
                HStack {
                    TextField("Page", text: $jump).frame(maxWidth: 70).onSubmit(go)
                        .accessibilityLabel("PDF page number")
                    Button("Go", action: go)
                    Text("\(session.page) / \(session.document?.pageCount ?? 0)").lineLimit(1).minimumScaleFactor(0.8)
                    Spacer(minLength: 0)
                }.padding(8)
                VStack(alignment: .leading, spacing: 6) {
                    TextField("Find text", text: $query).onSubmit(search)
                        .accessibilityLabel("Find in PDF")
                    HStack {
                        Button("Find", action: search)
                        Button("Clear") { query = ""; search() }
                    }
                }.padding(.horizontal, 8).padding(.bottom, 8)
                Picker("Sidebar", selection: Binding(get: { session.sidebar }, set: {
                    _ = session.apply(.init(sidebar: $0))
                })) {
                    Text("Hidden").tag(DisplayPDFUpdate.Sidebar.none)
                    Text("Outline").tag(DisplayPDFUpdate.Sidebar.outline)
                    Text("Thumbnails").tag(DisplayPDFUpdate.Sidebar.thumbnails)
                }.padding(.horizontal, 8).padding(.bottom, 8)
                if navigationError { Text("Page or search is out of range.").modifier(SoftmaxErrorText()).padding(8) }
                // A separate wrapping row never takes width from Find/Clear.
                if let status = session.searchOutcome.status {
                    PDFSearchStatusLabel(status: status,
                        identifier: session.searching ? "pdf-searching" : "pdf-search-outcome")
                        .frame(maxWidth: .infinity, alignment: .leading).padding(8)
                }
                Divider()
                // Sidebar sits above, not beside the PDF: it cannot squeeze out the page at 320 pt.
                if session.sidebar != .none {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 6) {
                            if session.sidebar == .outline {
                                if session.outline.isEmpty { Text("No outline in this PDF") }
                                ForEach(session.outline) { entry in
                                    Button { navigate(entry.page) } label: {
                                        Text(verbatim: entry.title).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                            } else {
                                ForEach(1...max(1, session.document?.pageCount ?? 1), id: \.self) { page in
                                    Button { navigate(page) } label: {
                                        HStack {
                                            if let image = session.document?.page(at: page - 1)?.thumbnail(of: NSSize(width: 48, height: 60), for: .cropBox) {
                                                Image(nsImage: image).resizable().scaledToFit().frame(width: 48, height: 60)
                                            }
                                            Text("Page \(page)")
                                        }
                                    }.accessibilityLabel("Go to page \(page)")
                                }
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
                    }.frame(maxHeight: 100 * scale)
                    Divider()
                }
                PDFNativeView(session: session)
            }
        }
    }
    private func navigate(_ page: Int) { navigationError = session.apply(.init(page: page)) == nil }
    private func go() {
        guard let page = Int(jump) else { navigationError = true; return }
        navigate(page)
    }
    private func search() { navigationError = session.apply(.init(search: query)) == nil }
}

/// A wrapping native label exposes the actual status geometry and ink to
/// accessibility and the 1x contrast checks, unlike a SwiftUI Text drawing.
private struct PDFSearchStatusLabel: NSViewRepresentable {
    let status: String
    let identifier: String
    @Environment(\.softmaxTextScale) private var scale
    @Environment(\.colorScheme) private var scheme
    func makeNSView(context: Context) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: "")
        label.isSelectable = false
        return label
    }
    func updateNSView(_ label: NSTextField, context: Context) {
        label.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        label.textColor = surfaceColor(light: SoftmaxDesignTokens.Light.ink, dark: SoftmaxDesignTokens.Dark.ink)
        label.font = .systemFont(ofSize: SoftmaxDesignTokens.fontBody * CGFloat(scale))
        label.stringValue = status
        label.setAccessibilityLabel(status)
        label.setAccessibilityIdentifier(identifier)
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSTextField, context: Context) -> CGSize? {
        let width = max(0, proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? 280)
        let height = nsView.cell?.cellSize(
            forBounds: NSRect(x: 0, y: 0, width: width, height: .greatestFiniteMagnitude)).height ?? 0
        return CGSize(width: width, height: ceil(height))
    }
}

private struct PDFNativeView: NSViewRepresentable {
    let session: PDFSurfaceSession
    @Environment(\.colorScheme) private var scheme
    func makeNSView(context: Context) -> PDFView { session.view }
    func updateNSView(_ view: PDFView, context: Context) {
        view.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        view.backgroundColor = .windowBackgroundColor
    }
    static func dismantleNSView(_ view: PDFView, coordinator: ()) { view.document = nil }
}
