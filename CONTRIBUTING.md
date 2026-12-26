# Contributing to Nexus CLI

Thank you for your interest in contributing to the Nexus CLI.

## Getting Started

1. Fork the repository
2. Clone your fork: `git clone https://github.com/<your-username>/nexus-cli.git`
3. Create a branch: `git checkout -b feature/my-feature`
4. Install the pre-commit hook: `cp hooks/pre-commit .git/hooks/pre-commit && chmod +x .git/hooks/pre-commit`

## Requirements

- Rust >= 1.86 (install via [rustup](https://rustup.rs))
- `cargo fmt` and `cargo clippy` must pass without warnings

## Development Workflow

```bash
# Build
cargo build

# Run tests
cargo test --workspace

# Format code
cargo fmt --all

# Lint
cargo clippy --workspace -- -D warnings
```

## Pull Request Guidelines

- Keep PRs focused on a single change
- Include tests for new functionality
- Ensure `cargo test --workspace`, `cargo fmt --check`, and `cargo clippy` pass
- Write clear commit messages following [Conventional Commits](https://www.conventionalcommits.org/)
- Describe changes on their own terms: no references to internal decision records or work items in code, docs, changelog or commit messages (`scripts/ci/internal_refs_check.sh` checks tracked files in CI)

### From pull request to `main`

1. Branch from `main` and open the pull request against `main`. User-visible changes also update `README.md` and add an entry under `## [Unreleased]` in `CHANGELOG.md`.
2. CI has to be green: formatting, clippy, the tests on Linux and macOS, the build with the minimum Rust version, the secret scan and the internal references check.
3. Pull requests are squashed into one commit; its message follows Conventional Commits.

Maintainers may commit changes that only touch documentation directly to `main`.

### Review findings

CodeRabbit may review a pull request. `@coderabbitai review` asks for a review, `@coderabbitai pause` and `@coderabbitai resume` stop and restart the automatic ones, and `@coderabbitai ignore` in the description skips the pull request.

Check a finding against the code first, then do one of these:

- **Fix it** in the same pull request, with a test where behaviour changes.
- **Defer it** to an issue when it is outside the scope of the pull request.
- **Dismiss it** with a short reason when it does not hold.

### Releases

The version bump and the changelog heading go through a pull request of their own. Maintainers then tag that commit on `main` with a signed tag once its CI is green; the tag starts the release build.

## Reporting Bugs

Open an issue on GitHub with:
- Your OS and architecture
- Nexus CLI version (`nexus --version`)
- Steps to reproduce
- Expected vs. actual behavior

## Code of Conduct

This project follows the [Contributor Covenant Code of Conduct](CODE_OF_CONDUCT.md).
