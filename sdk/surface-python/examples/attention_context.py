"""Run: cd sdk/surface-python && uv run --locked python examples/attention_context.py

Offline caller-owned usage, not a live router/provider/memory integration. A real
caller records every input and exact fragment charge, generates notes externally,
and acknowledges rollover only after its own persistence reports durable success.
The example intentionally performs no persistence writes or provider calls.
"""
from coglet_surface.attention_context import Attention, Fragment, Limits


def main() -> None:
    attention = Attention(Limits(notes_max=1), Fragment("SYSTEM\n", 7),
                          Fragment("PRESENCE\n", 9))
    attention.event(1, Fragment("goal\n", 5))
    summary = attention.begin(2)
    # External work could be outstanding here; event processing does not wait.
    attention.event(3, Fragment("new event\n", 10))
    attention.complete(4, summary.generation, Fragment("NOTE 1\n", 7))
    assert attention.prompt(4).text == "SYSTEM\nPRESENCE\nNOTE 1\nnew event\n"

    summary = attention.begin(5)
    attention.complete(6, summary.generation, Fragment("NOTE 2\n", 7))
    rollover = attention.rollover
    assert rollover is not None
    assert rollover.oldest.fragment.text == "NOTE 1\n"
    assert "NOTE 2\n" not in attention.prompt(6).text
    # No real persistence occurs in this example. This is a supplied scripted
    # successful terminal, not evidence of memory adapter durability.
    scripted_durable_success = True
    attention.acknowledge(7, rollover.oldest.generation,
                          rollover.replacement.generation,
                          persisted=scripted_durable_success)
    prompt = attention.prompt(8)
    assert prompt.text == "SYSTEM\nPRESENCE\nNOTE 2\n"
    assert prompt.tokens == 23
    print(prompt.text, end="")
    print(f"supplied token charge: {prompt.tokens}; no provider or memory I/O")


if __name__ == "__main__":
    main()
