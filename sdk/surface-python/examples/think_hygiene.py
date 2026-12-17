"""Run with: PYTHONPATH=. python examples/think_hygiene.py (from surface-python).

No provider or real-world effects: the local list is the caller's dispatch sink.
"""
from coglet_surface.think_hygiene import Refused, ReplyDecision, Think


def main() -> None:
    think = Think(1_000_000)
    effects = []
    sent = []

    def dispatch(tool: str, args: dict) -> bool:
        try:
            think.admit_tool(tool, args)  # BEFORE any effect
        except Refused as refusal:
            assert refusal.reason == "duplicate_tool"
            return False
        effects.append((tool, args))
        return True

    think.charge_thinking(10)
    assert dispatch("write", {"target": "local", "value": 1})
    before = (think.used, think.history_bytes)
    think.charge_thinking(5)  # repair uses the SAME think
    assert not dispatch("write", {"value": 1, "target": "local"})
    assert len(effects) == 1
    assert (think.used, think.history_bytes) == (before[0] + 5, before[1])
    assert think.recall([]).message == "Recall found nothing."

    accumulated = ""
    for chunk in ("Answer: go", "go", "go"):
        accumulated += chunk
        decision = think.check_reply(accumulated)
        if decision is ReplyDecision.STOP:
            break
    else:
        sent.append(accumulated)  # publish ONLY the checked final reply
    assert think.stopped and sent == []
    print("duplicate_effects=0 admitted_effects=1 stopped_reply_withheld=true")


if __name__ == "__main__":
    main()
