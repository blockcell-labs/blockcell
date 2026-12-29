import unittest

from coding_benchmark import compare, summarize


class BenchmarkTests(unittest.TestCase):
    def test_comparison_uses_only_shared_tasks_and_preserves_missing_data(self):
        result = {"task": "shared", "pass": True, "wall": 4}
        previous = summarize([result, dict(result, task="extra")], [])
        current = summarize([dict(result, wall=2)], [{"task": "shared", "usage": {"prompt_tokens": 30, "completion_tokens": 10}, "tool_calls_out": 3}])
        report = compare(previous, current)
        self.assertEqual(report["tasks"], ["shared"])
        self.assertEqual(report["current"]["tokens"], 40)
        self.assertEqual(report["current"]["tool_calls"], 3)
        self.assertIsNone(report["previous"]["tokens"])
        self.assertEqual(report["delta"]["wall_seconds"], -2)
        self.assertIsNone(report["delta"]["tokens"])

    def test_partial_usage_or_no_common_tasks(self):
        rows = summarize([{"task":"demo", "pass":False, "wall":1}], [{"task":"demo", "usage":{"prompt_tokens":3}}])
        self.assertIsNone(rows["demo"]["tokens"])
        with self.assertRaises(ValueError):
            compare(rows, {})
