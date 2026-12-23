import AppKit
import SoftmaxCore

/// Runs the clock for `RemindersCore` and shows due reminders in Babybear's bubble, whatever
/// the reply choices are.
@MainActor final class ReminderClock {
    private let core: RemindersCore
    private var timer: Timer?

    /// `mayShow` says whether Babybear is free to show one, given whether it is new.
    init(core: RemindersCore, presenter: ReplyPresenter, mayShow: @escaping (_ isNew: Bool) -> Bool) {
        self.core = core
        core.present = { [weak presenter] reminder, isNew in
            mayShow(isNew) && presenter?.remind(reminder.text, id: reminder.id) == true
        }
        core.withdraw = { [weak presenter] in presenter?.withdrawReminder($0) }
        core.chime = { NSSound(named: "Glass")?.play() }
        core.onChange = { [weak self] in self?.schedule() }
        presenter.onReminderDismissed = { [weak core] in core?.done($0) }
        schedule()
    }

    private func schedule() {
        timer?.invalidate(); timer = nil
        guard let wait = core.wait else { return }
        let timer = Timer(timeInterval: wait, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { () -> Void in self?.core.tick(); self?.schedule() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }
}
