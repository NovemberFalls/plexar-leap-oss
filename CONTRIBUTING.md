# Contributing

- An app Leap handles badly: open an issue with what you said, what happened, and the app's name and version. "Log error"
  saves the details on your computer. **Look through the picture and the text before you share them**: they hold
  whatever was on your screen.
- A note for an app (`clients/leap/src/notes`): shortcuts and places only, checked in the app, 3000 characters at most.
- Code: `cargo fmt --all`, `cargo clippy --workspace --all-targets` and `cargo test --workspace` in `clients` pass
  without warnings. A fix comes with a test that fails without it.
- New dependencies: only when a few lines cannot do it, under a permissive licence.
- By contributing you agree that your work is under the MIT licence.
