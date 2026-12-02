# freek.dev

Source code for [freek.dev](https://freek.dev), built with `laravel-rust =0.1.0`.

The application started from the official Laravel CLI's Rust skeleton and retains the blog's existing design, URLs and MySQL content schema. It uses embedded MiniJinja templates rather than the skeleton's Inertia frontend. Rust 1.100.1 is pinned in `rust-toolchain.toml`. Cargo publication is disabled.

Framework and Spatie dependencies come from crates.io, with exact versions and checksums in `Cargo.lock`. Building does not require a private GitHub token.

## Local development

```sh
cp .env.example .env
mkdir -p storage
cargo run -- key:generate
npm ci
npm run build
cargo run --features fixtures -- fixtures:create
cargo run --features fixtures -- serve
```

The example configuration uses SQLite and log mail. `fixtures:create` requires a new, disposable SQLite database in a local environment. It creates three sample posts and a verified non-admin account, `reader@example.test`, with password `fixture-password`. It refuses existing tables. Never use fixtures with real data or deploy this account.

Templates are embedded at compile time. Rebuild the binary after changing `resources/views`. Vite builds the original Tailwind CSS and JavaScript into `public/build`.

## Application layout

- `src/app.rs` configures the application, providers, migrations, views, middleware and error reporting.
- `src/routes` defines public, session-backed and MCP route groups.
- `src/http/handlers` contains public pages, authentication, submissions, MCP and application-owned admin handlers.
- `src/http/middleware` contains authorization, presentation, legacy redirects and image metadata middleware.
- `src/models` contains the blog's database models.
- `src/config` configures application services and native session, cache and queue storage.
- `src/console` contains commands and scheduling; `src/jobs` contains queued work.
- `src/services` contains shared publishing, newsletter, search, analytics and provider operations.
- `src/preview` contains guarded disposable-fixture and read-only-copy tooling.
- `src/testing.rs` builds the real application kernel for the integration tests.

## What runs

Public pages include posts, topics, archives, search, community links, newsletter editions, profile pages and Atom feeds. Historical URLs and redirects are retained. Authentication includes registration, verification, password reset and signed moderation links. The `/admin` screens use application-owned templates, not Filament, and require the source blog's authorized email identity.

`/mcp/posts` exposes the original nine tools with Sanctum SHA-256 token lookup, expiry, authorization and throttling. Tokens are never accepted through query strings. Existing bcrypt hashes and APP_KEY-backed signed links have fixture tests. PHP sessions, remember-me cookies and queued PHP payloads are deliberately not imported; users sign in again.

Native database storage uses separate `rust_sessions`, `rust_cache`, `rust_jobs`, failure/batch and package tables. Apply reviewed additive migrations before selecting their database drivers. Files under `database/source` and `tests/fixtures/mysql-source-additions.sql` contain destructive disposable-test DDL, not production migrations.

## Commands and providers

```sh
cargo run -- route:list
cargo run -- blog:publish-scheduled-posts
cargo run -- newsletter:sync-campaigns
cargo run -- newsletter:generate
cargo run -- analytics:refresh-popular
cargo run -- site-search:crawl --sync
```

Newsletter generation creates a Mailcoach draft; it never sends or schedules a campaign. Campaign sync imports sent editions. Registration opt-in uses the SDK and retains newsletter confirmation. Transactional mail uses `MAIL_MAILER=mailcoach` only when explicitly configured; local fixtures use `log`.

The native scheduler defines response-cache clearing, campaign sync, site-search crawling, popular-post refresh and scheduled publication in `Europe/Brussels`. Registration does not start a scheduler or worker. Database jobs require a separate `queue:work database` process and their native tables. Existing queued job names are explicitly retained across application-module moves.

Production guest GET pages and feeds use a five-minute edge lifetime and a one-minute browser lifetime. The edge lifetime is temporarily bounded while purge eviction is investigated; restore the original one-day lifetime only after save and publish reliably evict cached responses. Session cookies, authorization, draft previews, signed links and account/submission/admin routes bypass caching at the origin. An already-cached public response contains no private data or same-origin form tokens. Configure `LARAVEL_CLOUD_PURGE_TOKEN` and `LARAVEL_CLOUD_ENVIRONMENT_ID` for synchronous invalidation after committed content changes; the purge does not need a queue table or worker. Purge failures are reported without undoing saved content. Verify private-response safety and actual expiry before leaving Cloud's cache strategy enabled.

OG capture, social posting and AI tagging default to off through `BLOG_OG_CAPTURE_ENABLED`, `BLOG_SOCIAL_ENABLED` and `BLOG_AI_TAGGING_ENABLED`. Keep providers disabled during fixture checks. Capture uses the OG-image package's Cloudflare integration; normal post requests do not capture screenshots. Provider tests use loopback servers and fakes, not real accounts. Existing storage URLs remain readable without adding an upload proxy.

### Flare

`flareapp =0.3.1` uses the official `laravel` feature and provider in `src/app.rs`. It reports failed requests, jobs, scheduled tasks and workflows, and handled errors passed to `laravel::report()`. The provider owns the client lifecycle and avoids duplicate panic reports. It does not start a client or register reporting hooks in the testing environment.

Configure `FLARE_KEY` securely, `FLARE_TRACES_SAMPLE_RATE=0.1`, `FLARE_SEND_LOGS=info` and `RUST_LIB_BACKTRACE=1`. `APP_ENV` supplies the environment unless `FLARE_ENVIRONMENT` overrides it. Release builds retain limited debug information for file and line numbers. Host metadata is enabled and client IP censorship stays on. The provider redacts sensitive request fields, but error text, logs and traces still leave the application, so they must not contain secrets.

The guarded `flare:test-isolated` fixture command sends one fixed error only in the isolated copy environment. It requires separate authorization. A drained queue or tracking UUID is not proof of dashboard ingestion; verify the HTTP acceptance and dashboard separately.

## Checks

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
npm ci && npm run build && npm test
```

The integration tests run real HTTP handlers, SQLite queries, sessions, jobs and provider fakes. Original-PHP-schema MySQL tests are opt-in and require empty loopback databases whose names begin with `freek_migration_test`:

```sh
BLOG_TEST_MYSQL_URL=mysql://root@127.0.0.1/freek_migration_test_http \
  cargo test --all-features --locked --test mysql -- --ignored
BLOG_TEST_MYSQL_URL=mysql://root@127.0.0.1/freek_migration_test_mcp \
  cargo test --all-features --locked --test mcp -- --ignored
```

Create each disposable database before its test. The suites reject remote or nonempty databases. MySQL 8.4 runs in CI. `tests/fixtures/README.md` records the source-schema and PHP-generated fixture provenance.

Copy tooling has separate opt-in tests in `tests/cloud_copy.py` and `tests/copy_preview.py`. Install `scripts/requirements-copy.txt` in a virtual environment first. The latter requires `BLOG_LOCAL_COPY_TESTS=1`, a built fixtures binary and a disposable local database server with permission to create and remove its own databases/users. Never relax its loopback guards for production.

## Deployment

Laravel Cloud builds with `sh scripts/cloud-build.sh` and starts with `freek-dev serve`. Templates are embedded and assets are built during deployment. `/up` checks boot health; `/oh-dear-health-check-results` separately checks database, environment and debug configuration and requires the existing health secret.

Deployments must preserve the existing APP_KEY, database identity, health secret and storage configuration. A source-only deployment does not authorize migrations, fixture commands, provider activation or new workers. Scheduler, worker, mail, cache and session choices are explicit environment settings, not consequences of installing the app.

`BLOG_READONLY_COPY=1` is only for the separately guarded isolated preview. It blocks account/submission/moderation mutations, provider work and draft previews, forces log mail and memory sessions, and fails public data requests closed until the copy readiness gate is verified. The copy/import scripts are operator tools, not part of application boot. Their test coverage does not authorize a production export or restore.

## Remaining work

The application is runnable, but this is not a claim that every original workflow or every Cloud configuration has been validated.

- Recommendation submission, testimonial submission/avatar conversion and some source CLI, backup and pruning operations remain unported.
- External Mailcoach delivery/template wrapping, the optional Mailgun transport, real social posting, GA4 delivery, capture and AI provider behavior need separate validation. OpenAI embeddings and related-post computation remain inactive, like the commented-out source chain.
- Long-running schedulers/workers, restart recovery, multi-replica storage and the source's detached Cloud crawl lifecycle need operational checks before activation.
- Legacy PHP sessions are not migrated. Full original-schema coverage, remaining SEO/JavaScript details and real media conversions need further checks.
- MCP writes return their saved result when an after-commit callback fails, while pre-commit failures roll back. Editing a published post preserves its publication date unless explicitly changed; publishing now sets the current Brussels time.

The PHP behavior reference for the migration is `spatie/freek.dev` at `1ef00da4b032f18b1356adc1708cf0d12d4fa0c1`.
