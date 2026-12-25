"""Every literal control route and role must be in the app surface contract.

One control that fails to register makes the whole app surface unavailable until restart.
"""
from pathlib import Path
import re
import unittest

APP = Path(__file__).resolve().parents[2]
CONTRACT = (APP / "Surface/softmax-app.cddl").read_text()


def literals(rule):
    line = re.search(rf"^{rule} = (.*)$", CONTRACT, re.M).group(1)
    return set(re.findall(r'"([^"]+)"', line))


def used(name, then=""):
    """Literal values of the argument, only where `then` comes next, so another call's `role:` is not a control's."""
    found = {}
    for path in (APP / "Sources/SoftmaxApp").rglob("*.swift"):
        for value in re.findall(rf'\b{name}: "([^"\\]+)"{then}', path.read_text()):
            found.setdefault(value, set()).add(path.name)
    return found


class ControlRegistrationTests(unittest.TestCase):
    def test_routes_are_in_the_contract(self):
        routes = literals("app-location") | literals("app-settings-route") | literals("app-onboarding-route")
        self.assertIn("plugins", used("route"))
        self.assertEqual({r: f for r, f in used("route").items() if r not in routes}, {})

    def test_roles_are_in_the_contract(self):
        roles = used("role", then=r",\s*label:")
        self.assertLessEqual({"button", "disclosure", "tab", "text_editor", "text_field", "toggle"}, set(roles))
        self.assertEqual({r: f for r, f in roles.items() if r not in literals("app-role")}, {})


if __name__ == "__main__":
    unittest.main()
