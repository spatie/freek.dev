# Laravel for Rust Application

This is freek.dev, a Laravel for Rust application with embedded MiniJinja templates and the blog's existing Tailwind CSS and JavaScript. It does not use Inertia, React, or TypeScript.

## Project Layout

- `src/app.rs` — Application configuration (`Application::configure()`), migrations, auth, routing, and middleware.
- `src/routes/` — Route definitions (`public.rs`, `web.rs`, `mcp.rs`).
- `src/http/handlers/` — Request handlers organized by resource.
- `src/http/middleware/` — Application authorization, presentation, redirect, and image metadata middleware.
- `src/models/` — Database models and factories.
- `src/config/` — Application configuration structs.
- `src/console/` — Console commands and scheduling; `src/jobs/` contains queued work.
- `database/migrations/` — Forward-only Rust migrations for native application storage.
- `resources/views/` — Embedded MiniJinja templates. Rebuild the binary after template changes.
- `resources/css/` and `resources/js/` — The existing blog's frontend assets.
- `src/testing.rs` and `tests/` — Real application-kernel tests with disposable SQLite and opt-in original-schema MySQL fixtures. Existing tests configure their own fixture schema rather than calling `refresh_database()`.

## Commands

- Run tests: `cargo test --all-features --locked` (filter by name, e.g. `cargo test --all-features posts`)
- Run app commands: `laravel <command>` (e.g. `laravel route:list`, `laravel list`, `laravel migrate`), or `cargo run -- <command>` if the `laravel` CLI is not installed
- Lint Rust: `cargo clippy --all-targets --all-features --locked -- -D warnings`
- Format Rust: `cargo fmt --all`
- Test frontend: `npm test`
- Build frontend assets: `npm run build`

## Conventions

- Check the installed framework docs first. Never guess Laravel for Rust APIs from Laravel PHP or other Rust frameworks—use the `writing-laravel-rust-apps` skill to locate and read the exact Markdown docs for the installed `laravel-rust` version.
- The pinned crates.io `laravel-rust =0.1.0` excludes its `docs/` directory. If the upstream docs-path helper returns a missing directory, read the official guides at `https://laravel.com/rust/docs` and verify APIs against the installed crate source before using them.
- Check sibling files before adding new code and match the application's existing patterns. Be disciplined about creating new folders—organize cleanly by domain, keep a model's factory and policy in the same file as the model, and group small sets of events or listeners together rather than splitting every type into its own file.
- Keep handlers lean and resource-oriented, using standard CRUD actions (`index`, `show`, `create`, `store`, `edit`, `update`, `destroy`). When an operation doesn't fit those verbs, create a focused sub-resource handler module rather than adding custom verb functions to an existing resource.
- Write expressive, direct, idiomatic Rust. Favor clear domain names, short cohesive functions, and shallow structure over layers of indirection (no speculative repositories or abstract wrappers). Use comments sparingly—only for a non-obvious *why*, never to narrate what the code does.
- Keep tests straightforward and focused on app behavior. Write HTTP feature tests (`app.get`, `app.post`, etc.) with subsystem fakes (`queue::fake`, `mail::fake`, etc.), and test jobs, listeners, and scheduled logic directly in their own test files. Verify changes with real tests rather than throwaway scripts, and do not test framework behavior itself.

## Skills

Load the relevant skill under `.agents/skills/` when working on these areas:

- `writing-laravel-rust-apps` — Locating version-matched framework docs, application structure, resource handlers, action functions, and Rust style.
- `database-and-models` — Models, typed queries, relationships, forward-only migrations, schema builder, and factories.
- `validation-and-input` — Typed request bodies (`Valid<T>`), query structs (`Query<T>`), authorization hooks, and custom rules.
- `auth-and-authorization` — Session/request authentication, auth pages, `#[policy]` structs, and permission checks.
- `queues-and-workflows` — Queued jobs, durable workflows, events, listeners, and scheduled tasks.
- `testing-laravel-rust-apps` — Writing feature tests, database/factory/seeder setup, faking subsystems, and testing jobs and scheduled code directly.

The skills retain the upstream framework's generic examples, including Inertia examples. For this app, return MiniJinja views from HTML handlers and use response/body assertions rather than Inertia assertions. Do not replace the existing frontend or test-fixture setup to match those examples.
