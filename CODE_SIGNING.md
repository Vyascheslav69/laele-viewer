# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

## What is signed

Only the Windows build of the **laele viewer** desktop app (`broadcaster/`): the installer `laele-viewer-setup-<version>.exe` and the executables inside it. Every signed file is built from this repository by GitHub Actions (`.github/workflows/instaladores.yml`) when a version tag (`v*`) is pushed. Nothing built on a personal computer is signed.

## Team roles

| Role | Members |
|---|---|
| Committers and reviewers | [Vyascheslav69](https://github.com/Vyascheslav69) |
| Approvers | [Vyascheslav69](https://github.com/Vyascheslav69) |

- **Committers** can change the source code in this repository.
- **Reviewers** review changes from other contributors before they are merged.
- **Approvers** approve each signing request in SignPath before a release is signed.

All members use multi-factor authentication on GitHub and SignPath.

## Privacy

See the [privacy policy](PRIVACY.md).
