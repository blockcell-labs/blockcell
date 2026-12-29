# Article 26: Test and release a Skill workflow

[Developer index](./00_index.md) · [中文](../26_skill_advanced.md)

Treat the Skill as a public interface. Existing callers rely on input names, output formats, error behavior and file locations. A change to a helper script must not silently break those promises.

## Separate responsibilities

| Layer | Responsibility | Evidence |
|---|---|---|
| `SKILL.md` | Activation, prerequisites, user confirmation and final reporting | A real conversation selects the correct flow and asks for missing information |
| `meta.yaml` and script assets | Required tools, validation, execution, failure and retry behavior | A command with documented arguments and a meaningful exit code |
| Fixtures and checks | Normal, edge and failure cases | An independent reader or downstream application accepts the output |

For example, a presentation exporter should create a file an existing reader can open. Asserting only that the new exporter produced its own private JSON shape would miss a compatibility regression.

## Release checklist

1. Validate packaging with `blockcell skills test ./skills/report_builder -i "Generate the sample report"`, substituting your actual path. Test each executable asset separately in a clean environment.
2. Run representative fixtures, including an empty document, Unicode paths, invalid input and a denied write. Repeat a successful call and check for unintended duplicates or overwritten user files.
3. Verify with a real agent in an isolated workspace. Check selection, tool admission, the resulting artifact and the final reply. A structural validation result alone is insufficient.
4. Document dependencies, supported versions and incompatible changes. Remove credentials, temporary output and private fixtures before sharing the package.
5. Keep a known-good copy outside the active Skills directory. After deployment, reload and repeat a smoke test. To recover, restore the previous package, reload and confirm its behavior. Restoring a Skill does not undo external side effects.

Compare [the tool system](./03_tools_system.md), [Skill execution](./04_skill_system.md) and [path policy](./22_path_access_policy.md).
