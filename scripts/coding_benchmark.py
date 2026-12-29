"""Compare two local BlockCell benchmark runs without invoking models or tasks."""

import argparse
import json
from collections import defaultdict
from pathlib import Path


def summarize(results, requests):
    grouped = defaultdict(list)
    for request in requests:
        grouped[request["task"]].append(request)
    tasks = {}
    for result in results:
        task = result["task"]
        if task in tasks:
            raise ValueError(f"duplicate task: {task}")
        calls = grouped[task]
        usage = [request.get("usage") or {} for request in calls]
        tokens = [report.get(field) for report in usage for field in ("prompt_tokens", "completion_tokens")]
        actions = [request.get("tool_calls_out") for request in calls]
        tasks[task] = {
            "passed": int(result["pass"] is True),
            "wall_seconds": result["wall"],
            "requests": len(calls) or None,
            "tool_calls": total(actions),
            "tokens": total(tokens),
        }
    return tasks


def total(values):
    if not values or any(type(value) not in (int, float) or value < 0 for value in values):
        return None
    return round(sum(values), 2)


def compare(previous, current):
    tasks = sorted(previous.keys() & current.keys())
    if not tasks:
        raise ValueError("no shared tasks")

    def metrics(rows):
        summary = {field: total([rows[task][field] for task in tasks]) for field in rows[tasks[0]]}
        summary["pass_percent"] = round(100 * summary["passed"] / len(tasks), 2)
        return summary

    before, after = metrics(previous), metrics(current)
    delta = {key: None if None in (before[key], after[key]) else round(after[key] - before[key], 2)
             for key in before}
    return {
        "tasks": tasks,
        "excluded": sorted(previous.keys() ^ current.keys()),
        "previous": before,
        "current": after,
        "delta": delta,
        "regressions": [task for task in tasks if previous[task]["passed"] > current[task]["passed"]],
        "fixed": [task for task in tasks if previous[task]["passed"] < current[task]["passed"]],
        "incomplete_tokens": [task for task in tasks if None in (previous[task]["tokens"], current[task]["tokens"])],
    }


def records(path):
    with path.open(encoding="utf-8") as source:
        for line in source:
            if line.strip():
                yield json.loads(line)


def load(runs, run):
    if not run or Path(run).name != run or run == "..":
        raise ValueError("expected a run name, not a path")
    requests = (dict(row, task=row["task"][len(run) + 1:]) for row in records(runs / "proxy.jsonl")
                if row["task"].startswith(run + "/"))
    return summarize(records(runs / run / "results.jsonl"), requests)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous")
    parser.add_argument("current")
    parser.add_argument("--runs", type=Path, default=Path(__file__).resolve().parents[1] / "blockcell_realtask_bench" / "runs")
    args = parser.parse_args()
    try:
        report = compare(load(args.runs, args.previous), load(args.runs, args.current))
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(json.dumps(report, ensure_ascii=False, indent=2))
