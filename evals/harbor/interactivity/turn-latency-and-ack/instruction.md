# turn-latency-and-ack

Drive 20 offline Face turns and grade production turn.latency snapshots.

Run `bash tests/test.sh`. Requires the prebuilt offline probe; see the library README.
Scores are normalized against budgets, not raw milliseconds. No live provider,
audio device, router service, or credentials are used.
