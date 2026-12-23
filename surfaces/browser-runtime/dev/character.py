"""Has the real model answer what dev/character.mjs wrote down.

    python3 dev/character.py REQUESTS KEY_FILE ANSWERS

KEY_FILE holds an OpenRouter API key that is meant for such tests, not that of a live
adapter, unless its owner agreed. It needs nothing but Python, and sends only the made-up
visits in REQUESTS and the key, only to OpenRouter. ANSWERS gets the answers
and what they cost, never the key. It asks each question once, at most MOST of them, and
only while DOLLARS covers DEAREST for one more. It does not run again for the same ANSWERS.
"""

import http.client
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request

URL = "https://openrouter.ai/api/v1/chat/completions"
MODEL = "openai/gpt-5.4"  # what the adapter uses unless told otherwise
TOKENS = 2000  # as the live adapter
MOST, DOLLARS = 60, 2.0
DEAREST = 0.15  # About twice what 16 KB of page, the talk and TOKENS can cost.


class Stay(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_):  # The key goes to no other address.
        return None


def keep(out, answers, spent, waits, ends):
    result = {**answers, "dollars": round(spent, 4), "seconds": waits, "ends": ends}
    with open(out, "w", encoding="utf-8") as file:
        json.dump(result, file, indent=1, ensure_ascii=False)


def main(requests, key_file, out):
    if os.path.exists(out):
        sys.exit(f"{out} exists: delete it only if it may cost as much once more")
    with open(key_file, encoding="utf-8") as file:
        key = file.read().strip()
    with open(requests, encoding="utf-8") as file:
        visits = json.load(file)
    if sum(map(len, visits.values())) > MOST:
        sys.exit("too many questions")
    send = urllib.request.build_opener(Stay).open
    answers, spent, waits, ends = {name: [] for name in visits}, 0.0, [], []
    for name, questions in visits.items():
        made = answers[name]
        for messages in questions:
            if spent + DEAREST > DOLLARS:
                sys.exit(f"stopped: ${spent:.2f} spent")
            text = re.sub(
                r"@@(\d+)@@",
                lambda m, made=made: json.dumps(made[int(m[1])])[1:-1],
                json.dumps(messages),
            )
            body = {
                "model": MODEL,
                "messages": json.loads(text),
                "max_completion_tokens": TOKENS,
                "usage": {"include": True},
            }
            headers = {
                "authorization": f"Bearer {key}",
                "content-type": "application/json",
            }
            began = time.monotonic()
            try:
                with send(
                    urllib.request.Request(URL, json.dumps(body).encode(), headers),
                    timeout=60,
                ) as response:
                    reply = json.load(response)
                choice = reply["choices"][0]
                answer, end = (
                    choice["message"]["content"] or "",
                    choice["finish_reason"],
                )
                cost = float((reply.get("usage") or {}).get("cost") or DEAREST)
            except urllib.error.HTTPError as error:
                keep(out, answers, spent, waits, ends)
                sys.exit(f"OpenRouter refused: HTTP {error.code}")
            except (
                OSError,
                ValueError,
                TypeError,
                LookupError,
                http.client.HTTPException,
            ) as error:  # It may have cost something all the same.
                answer, end, cost = "", type(error).__name__, DEAREST
            made.append(answer)
            ends.append(end)
            spent += cost
            waits.append(round(time.monotonic() - began, 1))
            keep(out, answers, spent, waits, ends)
    print(f"{len(waits)} answers, ${spent:.4f}, slowest {max(waits)} s")


if __name__ == "__main__":
    main(*sys.argv[1:])
