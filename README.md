# Freek.dev application

Private, incomplete migration of the public blog to `laravel-rust =0.1.0`. Rust 1.100.1 is pinned in `rust-toolchain.toml`; templates are embedded in the application binary. This repository must stay private. Cargo publication is disabled. Nothing here authorizes a deployment or access to production data.

The behavior reference is `spatie/freek.dev` at `1ef00da4b032f18b1356adc1708cf0d12d4fa0c1`. The original blog's CSS, assets and page copy are retained where translated. Filament resources, pages and widgets are excluded from this migration phase, not their underlying publishing/newsletter/analytics behavior.

## Run locally

Private Git dependencies require authenticated read access to the repositories listed in `Cargo.toml` and `Cargo.lock`. Use your normal Git credential manager; never put a token in a manifest or repository file.

```sh
cp .env.example .env
mkdir -p storage
cargo run -- key:generate
npm ci
npm run build
cargo run --features fixtures -- fixtures:create
cargo run --features fixtures -- serve
```

`fixtures:create` creates a new disposable SQLite schema and synthetic posts. It refuses non-local environments and non-SQLite connections. It does not drop or reset existing tables; use a new disposable database to run it again. It also creates a verified non-admin preview reader, `reader@example.test`, whose disposable password is `fixture-password`. Never run these fixtures against real data or expose this account in a deployment.

`QUEUE_CONNECTION=database` stores native jobs in `rust_jobs`, with `rust_failed_jobs`, `rust_job_batches` and `rust_job_batch_jobs` for failures and batches. No worker is started by the web server. The example mailer is `log`, so processing mail jobs does not send external mail. Run `cargo run -- queue:work database --stop-when-empty` with this disposable configuration to inspect delivery. Tests execute the database worker for reset mail and the Mailcoach opt-in job; this does not establish Cloud worker lifecycle support.

Registration opt-in uses `MAILCOACH_API_TOKEN`, `MAILCOACH_API_ENDPOINT` (the existing blog setting; SDK `MAILCOACH_ENDPOINT` also works), and `MAILCOACH_EMAIL_LIST_UUID`. The SDK is resolved only by the opt-in worker. It never skips newsletter confirmation. Do not configure real provider credentials for fixture validation.

Native sessions use `freekdev_rust_session`, `storage/framework/rust-sessions`, or the `rust_sessions` database table. Freek explicitly chose not to migrate PHP sessions/cookies/remember-me state; existing users sign in again. Existing accounts, bcrypt hashes and APP_KEY-backed signed links remain supported. Apply the two additive native-storage migrations with the framework's `migrate` command before using database sessions/queues. Do not point native workers at PHP job payloads; drain PHP queues before a future cutover. No production migration or drain has been performed.

## Current implementation

- Real framework HTTP routing, typed ORM models, MySQL/SQLite drivers, embedded MiniJinja templates and Vite/Tailwind assets.
- Homepage/originals pagination, topics/tag filtering, ID-based post routes, secret draft previews and archived direct access with search-exclusion headers.
- Three Atom feeds with numeric IDs, canonical links, original/PHP selection and empty-collection metadata.
- Dynamic old-slug/database redirects and explicit historical redirects.
- Trusted-editorial Markdown rendering, excerpts and outbound UTM processing. Untrusted community descriptions are escaped, not passed through the editorial renderer.
- Native login/logout, registration with Honeypot, verification resend and signed verification, database-backed single-use password resets, guest redirects, PHP bcrypt/HMAC fixtures, suspicious-login recording/device-cookie middleware. Registration checks HIBP in production using only a five-character SHA-1 prefix.
- Mailcoach SDK provider and durable registration opt-in job, tested against a loopback HTTP fixture. New accounts remain unverified/non-admin; opting out produces no subscription request.
- Source-schema import tests and Brussels civil `publish_date` handling, including independently PHP-generated winter/summer/day-boundary/DST-gap/fold expectations.
- Response caching on stateless listings/feeds, with namespace invalidation. Session/form routes are not put behind response-cache middleware.
- Site-search package integration, ranked post-ID deduplication, stale/private record filtering and crawl CLI. Application-level crawl validation remains outstanding.
- Community listing, verified-user ordinary link form, duplicate validation, queued moderation mail, signed approve/reject routes and idempotent approval. Approve-and-create-post is not implemented yet.
- Newsletter archive/detail templates and about/advertising/legal pages. The existing newsletter subscription form still targets the source Mailcoach endpoint; local validation never submits it.

## Verification

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
npm ci && npm run build
```

The HTTP suite uses isolated in-memory SQLite databases and the real application kernel. The separate MySQL test is ignored by default. To execute it, provision an **empty disposable local database** whose name starts with `freek_migration_test` and set `BLOG_TEST_MYSQL_URL` to its connection URL:

```sh
cargo test --all-features --locked --test mysql -- --ignored
```

The guard permits only `127.0.0.1` and the disposable name prefix, and refuses a nonempty database before importing `database/source/mysql-schema.sql` and the 42 DDL statements generated by executing every retained source PHP migration. It then runs HTTP, PHP date, imported bcrypt/reset-token, native database-session and queue-worker checks. Use `mysql://` for MySQL and `mariadb://` for MariaDB; their upsert dialects differ. See `tests/fixtures/README.md` for provenance. This is selective behavior coverage, not proof that all blog workflows work on the existing schema.

The workflow builds assets, formats/lints, runs the HTTP suite and explicitly executes the MySQL check against MySQL 8.4. It reads the **repository Actions secret** `SPATIE_GITHUB_TOKEN` only during locked Cargo fetching through a temporary GitHub credential helper. Later Cargo steps run offline. It does not clone the PHP blog, private framework-copy or Cloud smoke app. Hosted CI must run before any green-CI claim.

## Remaining work

This is a testable partial application, not a completed conversion or a Laravel Cloud support claim.

- **Database:** extend original-schema tests to every newly migrated workflow. `database/source` and `tests/fixtures/mysql-source-additions.sql` include DROP statements and are disposable test inputs, not safe production migrations. Cache tables/payloads also need explicit isolation before enabling persistent native cache stores.
- **Authentication and tokens:** admin authorization/health reporting and Sanctum tokens remain. Legacy sessions are deliberately not migrated. Native database-session reset invalidation and cookie/hash/signature behavior have targeted tests, not a blanket security certification.
- **Public pages:** archive/year navigation, music/releases, speaking/talks/videos, uses, demo, newsletter landing/confirmation/feedback pages, complete post/series/related/navigation/tweet views, advertising selection, metadata and original JavaScript behaviors. Some navigation destinations currently return 404.
- **Public submissions:** testimonial form/avatar upload and signed moderation, link approve-and-create-post, complete mail content and failure paths. Real log-mail delivery and SDK opt-in worker delivery are exercised; retry/exhaustion and external delivery remain. Source link submission validation is retained, but concurrent duplicate-URL submission has no database uniqueness guarantee.
- **Publishing and operations:** one application-owned save/publish path, scheduled publishing, source CLI/jobs, schedule-monitor integration, social posting, cache/Cloudflare invalidation, backups, health checks and pruning. No partial publishing substitute is exposed.
- **Newsletter:** transactional transport registration, newsletter draft generation and campaign synchronization. SDK registration and registration opt-in are implemented; no real newsletter API actions have run.
- **Analytics and AI:** popular-post URL aggregation/stale fallback, GA4 registration, Anthropic tagging, OpenAI embeddings and related-post computation.
- **Storage and images:** existing object-storage/media paths, testimonial avatar conversions, OG-image package/templates/rate-limit/queue integration, real capture and failure handling.
- **MCP:** authenticated `/mcp/posts` transport, original nine tool schemas/behavior, Sanctum SHA-256 token lookup/expiry, admin checks and throttling. The endpoint is not implemented rather than exposed without security.
- **Deployment validation:** no Cloud deployment has been attempted. Object storage, external providers, long scheduler processes and durable queue-worker lifecycle remain unverified. The separate smoke app is not proof of these blog workflows.

## Private dependency sources

Nine direct private Git repositories are pinned: `laravel-markdown-rust`, `laravel-tags-rust`, `laravel-feed-rust`, `laravel-missing-page-redirector-rust`, `laravel-site-search-rust`, `laravel-responsecache-rust`, `laravel-suspicious-login-rust`, `laravel-honeypot-rust`, and `laravel-mailcoach-sdk-rust`, all under `spatie`. Tags also fetches `spatie/laravel-translatable-rust`. Exact immutable revisions are in the manifest/lockfile. The framework and crawler are registry dependencies. Other package handoffs are not dependencies until explicitly integrated here.
