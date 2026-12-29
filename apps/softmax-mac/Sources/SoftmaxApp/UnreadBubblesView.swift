import AppKit
import SwiftUI
import SoftmaxCore

/// What the bubbles can ask for. Every action gets the app's router domain from the caller.
struct UnreadBubblesActions {
    /// Close one update; an empty id is the summary an older router leaves us with.
    var dismiss: (String) -> Void = { _ in }
    /// Have Babybear go through the app's updates as a reply.
    var open: () -> Void = {}
    var setExpanded: (Bool) -> Void = { _ in }
}

/// Unread updates as text bubbles, the newest nearest to the head and the stack farthest away.
struct UnreadBubblesView: View {
    nonisolated static let width: CGFloat = 280
    nonisolated static let maxHeight: CGFloat = 340
    /// Room for the shadow.
    nonisolated static let margin: CGFloat = 8

    let unread: UnreadBubbles
    let isBelowHead: Bool
    /// Natural height of all the bubbles, from `naturalHeight`.
    let contentHeight: CGFloat
    /// The list scrolls beyond this.
    var visibleHeight = UnreadBubblesView.maxHeight
    let actions: UnreadBubblesActions
    var bubbleWidth = UnreadBubblesView.width
    var onElementFrame: ((String, CGRect) -> Void)?

    var body: some View {
        if contentHeight > visibleHeight {
            ScrollView(.vertical) { list }
                .defaultScrollAnchor(isBelowHead ? .top : .bottom)
                .frame(width: bubbleWidth + Self.margin * 2, height: visibleHeight)
        } else {
            list
        }
    }

    private var list: some View {
        UnreadBubbleList(unread: unread, isBelowHead: isBelowHead, actions: actions, width: bubbleWidth, onElementFrame: onElementFrame)
    }

    @MainActor static func naturalHeight(_ unread: UnreadBubbles, width: CGFloat = UnreadBubblesView.width,
                                         scale: Double = UserDefaults.standard.object(forKey: "textScale") as? Double ?? 1) -> CGFloat {
        NSHostingView(rootView: SoftmaxWindowRoot {
            UnreadBubbleList(unread: unread, isBelowHead: false, actions: .init(), width: width)
                .environment(\.softmaxTextScale, scale)
        }).fittingSize.height
    }
}

private struct UnreadBubbleList: View {
    let unread: UnreadBubbles
    let isBelowHead: Bool
    let actions: UnreadBubblesActions
    let width: CGFloat
    var onElementFrame: ((String, CGRect) -> Void)?

    var body: some View {
        VStack(spacing: 6) {
            if !isBelowHead { stack }
            ForEach(isBelowHead ? unread.shown : unread.shown.reversed()) { update in
                UnreadBubble(label: unread.label, update: update, open: actions.open,
                             dismiss: { actions.dismiss(update.id) }, onElementFrame: onElementFrame)
                    .reportUnreadFrame("bubble.\(update.id)", to: onElementFrame)
            }
            if isBelowHead { stack }
        }
        .frame(width: width)
        .padding(UnreadBubblesView.margin)
        .fixedSize()
        .coordinateSpace(name: "unread.bubbles")
    }

    @ViewBuilder private var stack: some View {
        if unread.isExpanded {
            StackButton(title: "Show less", symbol: "chevron.\(isBelowHead ? "up" : "down")", layers: 0,
                        label: "Show fewer \(unread.label) updates", id: "update_bubbles.collapse",
                        isBelowHead: isBelowHead) { actions.setExpanded(false) }
        }
        if unread.stacked > 0 {
            // Without text to expand to, Babybear can still go through them.
            StackButton(title: unread.isExpanded ? "\(unread.stacked) older" : "\(unread.stacked) more",
                        symbol: "square.stack", layers: min(unread.stacked, 2),
                        label: "\(unread.stacked) more \(unread.label) updates, click to \(unread.canExpand ? "show" : "open") them",
                        id: "update_bubbles.stack", isBelowHead: isBelowHead) {
                if unread.canExpand { actions.setExpanded(true) } else { actions.open() }
            }
            .reportUnreadFrame("stack", to: onElementFrame)
        }
    }
}

private struct UnreadBubble: View {
    let label: String
    let update: HubUnreadUpdate
    let open: () -> Void
    let dismiss: () -> Void
    var onElementFrame: ((String, CGRect) -> Void)?
    @Environment(\.softmaxTextScale) private var scale

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Button(action: open) {
                Text(update.text)
                    .font(.system(size: 13 * scale))
                    .foregroundStyle(.primary)
                    .multilineTextAlignment(.leading)
                    // A narrow screen may prevent the card from widening enough.
                    .lineLimit(scale > 1 ? nil : 4)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                    .reportUnreadFrame("text.\(update.id)", to: onElementFrame)
            }
            .buttonStyle(.plain)
            .help(update.text)
            .accessibilityLabel("\(label): \(update.text)")
            .accessibilityHint("Opens the updates as a reply")
            .accessibilityIdentifier("update_bubble.open")
            Button(action: dismiss) {
                Image(systemName: "xmark").font(.system(size: 10 * scale, weight: .bold)).foregroundStyle(.secondary)
                    .frame(width: 18, height: 18).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss \(label) update")
            .accessibilityIdentifier("update_bubble.dismiss")
            .reportUnreadFrame("dismiss.\(update.id)", to: onElementFrame)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(BubbleCard())
    }
}

private struct StackButton: View {
    let title: String, symbol: String
    /// Cards peeking out behind the front one.
    let layers: Int
    let label: String, id: String
    let isBelowHead: Bool
    let action: () -> Void
    @Environment(\.softmaxTextScale) private var scale
    private static let peek: CGFloat = 5

    var body: some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Image(systemName: symbol)
                Text(title)
            }
            .font(.system(size: 12 * scale, weight: .semibold))
            .foregroundStyle(.secondary)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity)
            .background {
                ZStack {
                    ForEach((0...layers).reversed(), id: \.self) { layer in
                        BubbleCard()
                            .padding(.horizontal, CGFloat(layer) * 8)
                            .offset(y: CGFloat(layer) * Self.peek * (isBelowHead ? 1 : -1))
                    }
                }
            }
            .padding(isBelowHead ? .bottom : .top, CGFloat(layers) * Self.peek)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
    }
}

private struct BubbleCard: View {
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
        shape.fill(Color(nsColor: .windowBackgroundColor))
            .overlay(shape.strokeBorder(Color.primary.opacity(0.12), lineWidth: 1))
            .shadow(color: .black.opacity(0.18), radius: 3, x: 0, y: 1)
    }
}

/// Native layout tests can observe the actual SwiftUI controls without replacing their layout.
private extension View {
    func reportUnreadFrame(_ id: String, to report: ((String, CGRect) -> Void)?) -> some View {
        background {
            if let report {
                GeometryReader { proxy in
                    Color.clear.onAppear { report(id, proxy.frame(in: .named("unread.bubbles"))) }
                        .onChange(of: proxy.frame(in: .named("unread.bubbles"))) { _, frame in report(id, frame) }
                }
            }
        }
    }
}
