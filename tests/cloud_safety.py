"""Read-only checks for the explicitly isolated Cloud fixture application."""

import json
import os
import unittest
import urllib.request


@unittest.skipUnless(os.environ.get("BLOG_TEST_CLOUD") == "1", "opt-in isolated Cloud check")
class CloudSafety(unittest.TestCase):
    def test_scheduler_remains_disabled(self):
        environment = "env-a359fffd-46fd-4433-b29e-e0bd4f7ee17c"
        request = urllib.request.Request(
            f"https://cloud.laravel.com/api/environments/{environment}/instances",
            headers={
                "Accept": "application/json",
                "Authorization": "Bearer " + os.environ["LARAVEL_CLOUD_TOKEN"],
                "User-Agent": "Freek-dev-private-fixture-check",
            },
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            instances = json.load(response)["data"]
        self.assertTrue(instances, "The isolated application must have an instance")
        for instance in instances:
            with self.subTest(instance=instance["id"]):
                self.assertIs(instance["attributes"]["uses_scheduler"], False)
