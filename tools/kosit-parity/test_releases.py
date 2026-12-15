#!/usr/bin/env python3
"""Tests of releases.py, without network: python3 tools/kosit-parity/test_releases.py"""

import unittest
from pathlib import Path

import releases

PINS = releases.read_pins(Path(__file__).with_name("pins.env").read_text("utf-8"))


def release(tag, day, **flags):
    return {"tag_name": tag, "published_at": f"2026-{day}T00:00:00Z",
            "draft": False, "prerelease": False, **flags}


def upstream(extra=None):
    """Every pinned release, and `extra` ones per repository."""
    known = {repo: [release(tag, "06-01")] for repo, tag in releases.pinned_releases(PINS)}
    for repo, more in (extra or {}).items():
        known[repo] += more
    return known.__getitem__


class Releases(unittest.TestCase):
    def test_the_five_repositories_are_watched(self):
        self.assertEqual([repo for repo, _ in releases.pinned_releases(PINS)], [
            "itplr-kosit/validator",
            "itplr-kosit/validator-configuration-xrechnung",
            "itplr-kosit/xrechnung-testsuite",
            "itplr-kosit/xrechnung-schematron",
            "ConnectingEurope/eInvoicing-EN16931",
        ])

    def test_nothing_new(self):
        table, found = releases.report(PINS, upstream())
        self.assertFalse(found)
        self.assertEqual(len(table.splitlines()), 7)

    def test_new_release(self):
        repo = "itplr-kosit/validator"
        table, found = releases.report(PINS, upstream({repo: [
            release("v9.1.0", "08-01"), release("v9.0.0", "07-01"), release("v0.1", "05-01")]}))
        self.assertTrue(found)
        self.assertIn("**v9.0.0**, **v9.1.0** |", table)
        self.assertNotIn("v0.1", table)

    def test_drafts_and_prereleases_do_not_count(self):
        _, found = releases.report(PINS, upstream({"itplr-kosit/validator": [
            release("v9", "07-01", draft=True), release("v9-rc", "07-01", prerelease=True)]}))
        self.assertFalse(found)

    def test_seen_release(self):
        repo = "itplr-kosit/validator"
        new = upstream({repo: [release("v9.0.0", "07-01")]})
        table, found = releases.report({**PINS, "SEEN_RELEASES": f"x/y@v1 {repo}@v9.0.0"}, new)
        self.assertFalse(found)
        self.assertIn("v9.0.0 (seen)", table)

    def test_missing_pin_is_an_error(self):
        with self.assertRaises(ValueError):
            releases.report(PINS, lambda repo: [release("other", "07-01")])


if __name__ == "__main__":
    unittest.main()
