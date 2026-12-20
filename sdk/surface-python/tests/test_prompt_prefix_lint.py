"""Offline accepted-request prefix lint: direct-import, no provider or logging."""

from copy import copy, deepcopy
from dataclasses import asdict, FrozenInstanceError, replace
import hashlib
import unittest

from coglet_surface.planning_prompt import PromptTail, StablePrompt
from coglet_surface.prompt_prefix_lint import (
    PromptPrefixState, PromptPrefixWarning, observe_prompt_prefix,
)


def sha(system):
    return hashlib.sha256(system.encode("utf-8")).hexdigest()


def prompt():
    return StablePrompt("planner é", "Use the kit.", ["walk", "look"],
                        {"type": "object", "required": ["steps"]})


def tail(n=1):
    return PromptTail({"tick": n}, [n], [f"goal {n}"], {"cursor": n})


class PromptPrefixLintTests(unittest.TestCase):
    def test_first_accepted_seed_is_silent_for_absent_and_empty_baseline(self):
        for initial in (PromptPrefixState(), PromptPrefixState(None), PromptPrefixState("")):
            with self.subTest(initial=initial):
                self.assertFalse(initial.has_baseline)
                state, warning = observe_prompt_prefix(initial, "A", True)
                self.assertIsNone(warning)
                self.assertEqual(state, PromptPrefixState(sha("A")))
                self.assertTrue(state.has_baseline)
                self.assertFalse(initial.has_baseline)

    def test_empty_system_is_a_real_seed_and_change(self):
        state, warning = observe_prompt_prefix(PromptPrefixState(), "", True)
        self.assertIsNone(warning)
        self.assertTrue(state.has_baseline)
        self.assertEqual(state.system_sha256,
                         "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        next_state, warning = observe_prompt_prefix(state, "A", True)
        self.assertEqual(warning, PromptPrefixWarning(sha(""), sha("A")))
        self.assertEqual(next_state.system_sha256, sha("A"))
        _, warning = observe_prompt_prefix(next_state, "", True)
        self.assertEqual(warning, PromptPrefixWarning(sha("A"), sha("")))

    def test_all_volatile_tail_fields_preserve_baseline_and_request(self):
        stable, context = prompt(), tail()
        first = stable.build(context)
        state, _ = observe_prompt_prefix(PromptPrefixState(), first["system"], True)
        for field in ("observations", "events", "goals", "program"):
            changed = stable.build(replace(context, **{field: "volatile"}))
            before = deepcopy(changed)
            next_state, warning = observe_prompt_prefix(state, changed["system"], True)
            self.assertNotEqual(first["user"], changed["user"])
            self.assertIs(next_state, state)
            self.assertIsNone(warning)
            self.assertEqual(changed, before)

    def test_kit_and_schema_byte_changes_warn(self):
        stable = prompt()
        original = stable.build(tail())["system"]
        state, _ = observe_prompt_prefix(PromptPrefixState(), original, True)
        for changed in (replace(stable, kit=["look", "walk"]),
                        replace(stable, kit=["walk", "look", "new"]),
                        replace(stable, reply_schema={"type": "object", "required": ["acts"]})):
            with self.subTest(changed=changed):
                system = changed.build(tail())["system"]
                next_state, warning = observe_prompt_prefix(state, system, True)
                self.assertEqual(warning, PromptPrefixWarning(sha(original), sha(system)))
                self.assertEqual(next_state.system_sha256, sha(system))
                self.assertEqual(state.system_sha256, sha(original))

    def test_a_b_b_warns_once_and_a_b_a_warns_twice(self):
        for sequence, expected in ((["A", "B", "B"], [("A", "B")]),
                                   (["A", "B", "A"], [("A", "B"), ("B", "A")])):
            state, warnings = PromptPrefixState(), []
            for system in sequence:
                state, warning = observe_prompt_prefix(state, system, True)
                if warning is not None:
                    warnings.append(warning)
            self.assertEqual(warnings, [PromptPrefixWarning(sha(a), sha(b)) for a, b in expected])
            self.assertEqual(state.system_sha256, sha(sequence[-1]))

    def test_rejected_or_missing_system_preserves_empty_and_seeded_states(self):
        seeded, _ = observe_prompt_prefix(PromptPrefixState(), "A", True)
        for initial in (PromptPrefixState(), PromptPrefixState(""), seeded):
            for system, accepted in (("B", False), (None, True), (None, False), ("", False)):
                next_state, warning = observe_prompt_prefix(initial, system, accepted)
                self.assertIs(next_state, initial)
                self.assertIsNone(warning)
        # A rejected B neither advances nor erases A; accepting A stays silent.
        rejected, _ = observe_prompt_prefix(seeded, "B", False)
        after, warning = observe_prompt_prefix(rejected, "A", True)
        self.assertEqual(after, seeded)
        self.assertIsNone(warning)
        _, warning = observe_prompt_prefix(after, "B", True)
        self.assertEqual(warning, PromptPrefixWarning(sha("A"), sha("B")))

    def test_hashes_exact_utf8_without_normalization_or_reserialization(self):
        pairs = [("é", "e\u0301"), ("雪😀", "雪😀 "), ("a\nb", "a\r\nb"),
                 ('{"a":1,"b":2}', '{ "b":2, "a":1 }'), ("x\x00y", "xy")]
        for first, second in pairs:
            state, _ = observe_prompt_prefix(PromptPrefixState(), first, True)
            self.assertEqual(state.system_sha256, sha(first))
            changed, warning = observe_prompt_prefix(state, second, True)
            self.assertEqual(warning, PromptPrefixWarning(sha(first), sha(second)))
            self.assertEqual(changed.system_sha256, sha(second))
        state, _ = observe_prompt_prefix(PromptPrefixState(), "abc", True)
        self.assertEqual(state.system_sha256,
                         "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")

    def test_copied_states_and_independent_streams_do_not_share_updates(self):
        original, _ = observe_prompt_prefix(PromptPrefixState(), "A", True)
        for fork in (copy(original), deepcopy(original), replace(original)):
            changed, warning = observe_prompt_prefix(fork, "B", True)
            self.assertEqual(warning, PromptPrefixWarning(sha("A"), sha("B")))
            self.assertEqual(changed.system_sha256, sha("B"))
            self.assertEqual(fork, original)
            unchanged, warning = observe_prompt_prefix(original, "A", True)
            self.assertEqual(unchanged, original)
            self.assertIsNone(warning)
        independent, warning = observe_prompt_prefix(PromptPrefixState(), "B", True)
        self.assertIsNone(warning)
        self.assertNotEqual(independent, original)
        with self.assertRaises(FrozenInstanceError):
            original.system_sha256 = sha("B")

    def test_records_contain_only_digests_not_prompt_text(self):
        secret_a, secret_b = "private standing instructions", "private changed kit"
        state, _ = observe_prompt_prefix(PromptPrefixState(), secret_a, True)
        changed, warning = observe_prompt_prefix(state, secret_b, True)
        self.assertEqual(asdict(state), {"system_sha256": sha(secret_a)})
        self.assertEqual(asdict(changed), {"system_sha256": sha(secret_b)})
        self.assertEqual(asdict(warning), {"previous_sha256": sha(secret_a),
                                          "system_sha256": sha(secret_b)})
        self.assertNotIn(secret_a, repr((state, warning)))
        self.assertNotIn(secret_b, repr((changed, warning)))

    def test_invalid_baselines_and_warning_digests_are_refused(self):
        for invalid in ("plaintext", "a" * 63, "a" * 65, "A" * 64, "g" * 64, 0, False):
            with self.subTest(invalid=invalid):
                with self.assertRaises((TypeError, ValueError)):
                    PromptPrefixState(invalid)
                with self.assertRaises((TypeError, ValueError)):
                    PromptPrefixWarning(invalid, sha("A"))
                with self.assertRaises((TypeError, ValueError)):
                    PromptPrefixWarning(sha("A"), invalid)

    def test_invalid_observations_do_not_change_state(self):
        state, _ = observe_prompt_prefix(PromptPrefixState(), "A", True)
        for invalid in (b"A", 1, False, [], {}):
            with self.assertRaises(TypeError):
                observe_prompt_prefix(state, invalid, True)
        for invalid in (1, 0, None, "yes"):
            with self.assertRaises(TypeError):
                observe_prompt_prefix(state, "B", invalid)
        with self.assertRaises(UnicodeEncodeError):
            observe_prompt_prefix(state, "\ud800", True)
        # Refused text is not even encoded.
        self.assertEqual(observe_prompt_prefix(state, "\ud800", False), (state, None))
        self.assertEqual(state.system_sha256, sha("A"))


if __name__ == "__main__":
    unittest.main()
