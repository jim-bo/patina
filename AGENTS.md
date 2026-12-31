# Patina Agent Rules

Follow all project rules in [CLAUDE.md](CLAUDE.md) and
[CONTRIBUTING.md](CONTRIBUTING.md) (public-first separation, one issue per bug,
batching related fixes per pull request, language guides, and fresh-eyes
tryouts). In addition:

1. **Test UX before opening a pull request.** Any pull request touching
   `web-shell/`, the WASM viewer, server HTML pages, or `crates/patina-app` UI
   must be UX-tested before submission:
   - **Web / browser / phone UI:** run the app locally and verify desktop and
     phone viewports interactively via a browser agent (checking layout,
     interactions, wording, console, and network errors, plus a fresh-eyes
     tryout for user-visible features).
   - **Desktop UI (`crates/patina-app`):** run the relevant `tests/app.rs`
     suites (`ui::`, `behaviour::`, etc.) and visually inspect rendered
     headless screenshots (`--headless --screenshot` or
     `PATINA_SCREENSHOT_DIR`). Note any macOS- or Windows-only surfaces that
     cannot be verified on Linux.
2. **Coordinate merges; never merge unilaterally.** Wait for review and merge
   coordination even when CI is green, and never say in public commits, issues
   or pull requests what is kept in the private repository or discussed there.
3. **Pre-push CI checks:**
   - Run `node scripts/test-plan.mjs` before pushing to confirm the pull
     request's CI blast radius.
   - If you change any type or doc comment carrying `utoipa::ToSchema`, run
     `PATINA_UPDATE_DOCS=1 cargo test -p patina-server --test all openapi::`
     and commit `docs/openapi.json` in the same push.
   - Keep `#[cfg(test)] mod tests` at the bottom of Rust modules (no items
     after test modules, so `clippy::items_after_test_module` stays clean on
     newer stable Rust).
   - If you change `[profile.dev]` or `[profile.ci]` in root `Cargo.toml`,
     bump the `Swatinem/rust-cache` `key:` on affected jobs in
     `.github/workflows/ci.yml` (`rust-cache` does not overwrite exact hits).
