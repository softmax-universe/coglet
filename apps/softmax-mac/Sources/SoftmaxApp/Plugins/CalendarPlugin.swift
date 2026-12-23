import EventKit
import SoftmaxCore

/// Reads the calendars of this Mac's Calendar app. Consent is macOS's own.
@MainActor final class EventKitCalendar: CalendarReading {
    private var asking = false

    var access: CalendarAccess {
        switch EKEventStore.authorizationStatus(for: .event) {
        case .fullAccess: return .allowed
        case .notDetermined: return .notAsked
        default: return .refused
        }
    }

    func ask() {
        guard !asking else { return }
        asking = true
        Task {
            await Self.request()
            asking = false
        }
    }

    /// A store made before the person allows access stays empty, so each call makes its own.
    private nonisolated static func request() async {
        let store = EKEventStore()
        _ = try? await store.requestFullAccessToEvents()
    }

    /// The search blocks, so it stays off the main thread.
    func events(from: Date, to: Date) async -> [CalendarEvent] {
        await Task.detached(priority: .userInitiated) {
            let store = EKEventStore()
            let found = store.events(matching: store.predicateForEvents(withStart: from, end: to, calendars: nil))
            return found.compactMap { event -> CalendarEvent? in
                let declined = event.attendees?.contains { $0.isCurrentUser && $0.participantStatus == .declined } ?? false
                guard event.status != .canceled, !declined, let start = event.startDate, let end = event.endDate else { return nil }
                return CalendarEvent(title: event.title ?? "", start: start, end: end, isAllDay: event.isAllDay)
            }
        }.value
    }
}
