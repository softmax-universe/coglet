# barge-in-heard-honesty

Interrupt a 3000 ms speech fixture at 1200 ms; inspect persisted runtime.heard bytes.

Run `bash tests/test.sh`. Requires the prebuilt offline probe; see the library README.
Scores are normalized against budgets, not raw milliseconds. No live provider,
audio device, router service, or credentials are used.
