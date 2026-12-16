#!/usr/bin/env python3
"""Bounded, opt-in replay of explicitly exported influence metadata (stdlib only)."""
import argparse
import json
import os
from pathlib import Path
import sys
import tempfile
import unicodedata

MAX_INPUT_BYTES = 1024 * 1024
MAX_LINE_BYTES = 4096
MAX_ROWS = 4096
MAX_ID_BYTES = 128
MAX_CANDIDATES = 8
MAX_RECORDS = 2048
MAX_EPISODES = 256
MAX_OUTCOMES = 1_000_000
MAX_SNAPSHOT_BYTES = 1024 * 1024
MAX_OUTPUT_BYTES = 2 * 1024 * 1024
MAX_WORK = 8_000_000  # conservative state entries visited across all operations
U64_MAX = 2**64 - 1


class Refusal(Exception):
    def __init__(self, code):
        self.code = code


def require(condition, code):
    if not condition:
        raise Refusal(code)


def integer(value, low, high, code="invalid_integer"):
    require(type(value) is int and low <= value <= high, code)


def identifier(value):
    require(type(value) is str, "invalid_id")
    try:
        raw = value.encode("utf-8")
    except UnicodeError:
        raise Refusal("invalid_id") from None
    require(0 < len(raw) <= MAX_ID_BYTES and not any(
        unicodedata.category(c) == "Cc" for c in value), "invalid_id")


def fields(value, names):
    require(type(value) is dict and set(value) == set(names), "schema")


def candidates(value, nonempty=False):
    require(type(value) is list, "schema")
    require(int(nonempty) <= len(value) <= MAX_CANDIDATES, "candidate_limit")
    seen = set()
    for item in value:
        fields(item, ("id", "revision"))
        identifier(item["id"])
        integer(item["revision"], 1, U64_MAX)
        require(item["id"] not in seen, "duplicate_candidate")
        seen.add(item["id"])


def pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, "duplicate_key")
        result[key] = value
    return result


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":")).encode("utf-8")


def load(path):
    # Bounded read also catches a file that grows after stat. No ambient lookups.
    with open(path, "rb") as stream:
        raw = stream.read(MAX_INPUT_BYTES + 1)
    require(len(raw) <= MAX_INPUT_BYTES, "input_bytes")
    require(raw.endswith(b"\n"), "final_newline")
    lines = raw.split(b"\n")[:-1]
    require(1 <= len(lines) <= MAX_ROWS, "row_limit")
    require(all(0 < len(line) <= MAX_LINE_BYTES for line in lines), "line_bytes")
    rows = []
    for line in lines:
        try:
            row = json.loads(line.decode("utf-8"), object_pairs_hook=pairs,
                             parse_constant=lambda _: (_ for _ in ()).throw(Refusal("json")))
        except (ValueError, UnicodeError, RecursionError):
            raise Refusal("json") from None
        rows.append(row)
    fields(rows[0], ("version", "candidates"))
    require(type(rows[0]["version"]) is int and rows[0]["version"] == 1, "version")
    candidates(rows[0]["candidates"])
    for row in rows[1:]:
        require(type(row) is dict, "schema")
        if row.get("type") == "served":
            fields(row, ("type", "episode", "candidates"))
            integer(row["episode"], 1, U64_MAX)
            candidates(row["candidates"], nonempty=True)
        elif row.get("type") == "feedback":
            fields(row, ("type", "episode", "id", "revision", "score_permille"))
            integer(row["episode"], 1, U64_MAX)
            identifier(row["id"])
            integer(row["revision"], 1, U64_MAX)
            integer(row["score_permille"], -1000, 1000, "score_range")
        else:
            raise Refusal("record_type")
    # Preflight finite work, state and serialized output budgets before replay.
    ids = {item["id"] for row in rows[1:] if row["type"] == "served"
           for item in row["candidates"]}
    entries = min(len(ids), MAX_RECORDS)
    episode_sizes = sorted((len(row["candidates"]) for row in rows[1:]
                            if row["type"] == "served"), reverse=True)[:MAX_EPISODES]
    retained = sum(episode_sizes)
    require(len(rows) * (entries + retained + MAX_CANDIDATES) <= MAX_WORK, "work_limit")
    # Upper bounds include full numeric widths and escaped IDs twice per episode.
    id_bytes = max((len(encode(key)) for key in ids), default=2)
    snapshot_ceiling = 512 + entries * (id_bytes + 100) + retained * (2 * id_bytes + 100)
    require(snapshot_ceiling <= MAX_SNAPSHOT_BYTES, "snapshot_bytes")
    require(snapshot_ceiling + MAX_CANDIDATES * 360 + 512 <= MAX_OUTPUT_BYTES, "output_bytes")
    return rows


def weight(tally):
    numerator = tally["sum_permille"] * 1000
    quotient = abs(numerator) // (tally["count"] + 4)
    return -quotient if numerator < 0 else quotient


def replay(rows):
    records, episodes = {}, {}
    last, evicted, applied = 0, 0, 0
    for row in rows[1:]:
        episode = row["episode"]
        if row["type"] == "served":
            require(episode > last, "episode_order")
            served = {}
            for item in row["candidates"]:
                key, revision = item["id"], item["revision"]
                old = records.get(key)
                require(old is None or revision >= old["revision"], "stale_revision")
                if old is None or revision > old["revision"]:
                    records[key] = {"revision": revision, "count": 0, "sum_permille": 0}
                served[key] = revision
            episodes[episode] = {"served": served, "outcomes": {}}
            last = episode
            if len(episodes) > MAX_EPISODES:
                evicted = next(iter(episodes))
                del episodes[evicted]
            if len(records) > MAX_RECORDS:
                referenced = {key for e in episodes.values() for key in e["served"]}
                records = {key: t for key, t in records.items()
                           if t["count"] or key in referenced}
            require(len(records) <= MAX_RECORDS, "record_limit")
        else:
            require(episode in episodes, "evicted" if episode <= evicted else "unknown_episode")
            e = episodes[episode]
            key, revision, score = row["id"], row["revision"], row["score_permille"]
            require(key in e["served"], "not_served")
            require(e["served"][key] == revision, "revision_mismatch")
            if key in e["outcomes"]:
                raise Refusal("replay" if e["outcomes"][key] == score else "conflict")
            tally = records[key]
            require(tally["revision"] == revision, "stale_revision")
            require(tally["count"] < MAX_OUTCOMES, "outcome_limit")
            tally["count"] += 1
            tally["sum_permille"] += score
            e["outcomes"][key] = score
            applied += 1
    ranking = []
    for item in rows[0]["candidates"]:
        tally = records.get(item["id"])
        require(tally is None or item["revision"] >= tally["revision"], "stale_revision")
        ppm = weight(tally) if tally and tally["revision"] == item["revision"] else 0
        ranking.append(dict(item, weight_ppm=ppm))
    ranking.sort(key=lambda item: (-item["weight_ppm"], item["id"].encode("utf-8")))
    snapshot = {"version": 1, "last_episode": last, "evicted_through": evicted,
                "records": records, "episodes": {str(k): v for k, v in episodes.items()}}
    require(len(encode(snapshot)) <= MAX_SNAPSHOT_BYTES, "snapshot_bytes")
    result = {"version": 1, "ranking": ranking, "snapshot": snapshot,
              "evidence": {"served_episodes": sum(r["type"] == "served" for r in rows[1:]),
                           "applied_feedback": applied}}
    output = encode(result) + b"\n"
    require(len(output) <= MAX_OUTPUT_BYTES, "output_bytes")
    return output


def publish(output, destination, source):
    if destination is None:
        sys.stdout.buffer.write(output)
        return
    target = Path(destination)
    # Never overwrite an input, including symlink/hardlink aliases. New output only.
    require(not target.exists() and not target.is_symlink(), "output_exists")
    require(target.resolve() != Path(source).resolve(), "input_alias")
    temp = None
    try:
        with tempfile.NamedTemporaryFile(dir=target.parent, prefix=".influence-", delete=False) as stream:
            temp = stream.name
            stream.write(output)
            stream.flush()
            os.fsync(stream.fileno())
        # Atomic no-clobber publication, unlike replace() under a racing writer.
        os.link(temp, target)
    finally:
        if temp is not None:
            os.unlink(temp)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="explicit authorized JSONL export")
    parser.add_argument("--output", help="new output file; default: stdout")
    args = parser.parse_args(argv)
    try:
        output = replay(load(args.input))
        publish(output, args.output, args.input)
    except Refusal as error:
        sys.stderr.buffer.write(encode({"version": 1, "refusal": error.code}) + b"\n")
        return 2
    except (OSError, ValueError):
        # Do not echo paths, JSON values, or arbitrary OS error strings.
        sys.stderr.buffer.write(b'{"refusal":"io","version":1}\n')
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
