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

`QUEUE_CONNECTION=database` stores queued moderation mail in the local fixture database. No worker is started by the web server. The example mailer is `log`, so processing those messages does not send external mail. To inspect local delivery, use the framework's `queue:work` command with this disposable configuration. Durable-worker delivery has not yet been verified by the application tests.

## Current implementation

- Real framework HTTP routing, typed ORM models, MySQL/SQLite drivers, embedded MiniJinja templates and Vite/Tailwind assets.
- Homepage/originals pagination, topics/tag filtering, ID-based post routes, secret draft previews and archived direct access with search-exclusion headers.
- Three Atom feeds with numeric IDs, canonical links, original/PHP selection and empty-collection metadata.
- Dynamic old-slug/database redirects and explicit historical redirects.
- Trusted-editorial Markdown rendering, excerpts and outbound UTM processing. Untrusted community descriptions are escaped, not passed through the editorial renderer.
- Native session login/logout and signed email-verification handling, PHP bcrypt and HMAC fixtures, suspicious-login recording/device-cookie middleware.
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

The guard permits only `127.0.0.1` and the disposable name prefix. This test creates fixture tables, not an import of the existing blog schema. Passing it does not prove existing database, session or queue compatibility.

The workflow builds assets, formats/lints, runs the HTTP suite and explicitly executes the MySQL check against MySQL 8.4. It reads the **repository Actions secret** `SPATIE_GITHUB_TOKEN` only during locked Cargo fetching through a temporary GitHub credential helper. Later Cargo steps run offline. It does not clone the PHP blog, private framework-copy or Cloud smoke app. Hosted CI must run before any green-CI claim.

## Remaining work

This is a testable partial application, not a completed conversion or a Laravel Cloud support claim.

- **Database and dates:** import and test the exact source MySQL schema plus its later migrations using disposable fixtures. `database/source` contains documentary source inputs, including a schema dump with DROP statements; these are not safe production migrations. Existing `publish_date` DATETIME interpretation must be tested against Europe/Brussels, including DST and day boundaries. Current timestamp models do not establish this.
- **Sessions and tokens:** test and preserve existing PHP session serialization/encrypted cookie naming and remember-cookie restoration, not just new native sessions. Existing PHP password-reset records and API tokens have not been integrated. New native auth success does not prove old sessions survive.
- **Authentication:** registration with honeypot and newsletter opt-in, email-verification resend, password-reset forms/mail/storage, guest redirects, admin authorization and health reporting.
- **Public pages:** archive/year navigation, music/releases, speaking/talks/videos, uses, demo, newsletter landing/confirmation/feedback pages, complete post/series/related/navigation/tweet views, advertising selection, metadata and original JavaScript behaviors. Some navigation destinations currently return 404.
- **Public submissions:** testimonial form/avatar upload and signed moderation, link approve-and-create-post, complete mail content and failure paths, real worker delivery. Source link submission validation is retained, but concurrent duplicate-URL submission has no database uniqueness guarantee.
- **Publishing and operations:** one application-owned save/publish path, scheduled publishing, source CLI/jobs, schedule-monitor integration, social posting, cache/Cloudflare invalidation, backups, health checks and pruning. No partial publishing substitute is exposed.
- **Newsletter:** Mailcoach SDK and transactional transport registration, subscriber opt-in, newsletter draft generation and campaign synchronization.
- **Analytics and AI:** popular-post URL aggregation/stale fallback, GA4 registration, Anthropic tagging, OpenAI embeddings and related-post computation.
- **Storage and images:** existing object-storage/media paths, testimonial avatar conversions, OG-image package/templates/rate-limit/queue integration, real capture and failure handling.
- **MCP:** authenticated `/mcp/posts` transport, original nine tool schemas/behavior, Sanctum SHA-256 token lookup/expiry, admin checks and throttling. The endpoint is not implemented rather than exposed without security.
- **Deployment validation:** no Cloud deployment has been attempted. Object storage, external providers, long scheduler processes and durable queue-worker lifecycle remain unverified. The separate smoke app is not proof of these blog workflows.

## Private dependency sources

Seven direct private Git repositories are pinned: `laravel-markdown-rust`, `laravel-tags-rust`, `laravel-feed-rust`, `laravel-missing-page-redirector-rust`, `laravel-site-search-rust`, `laravel-responsecache-rust`, and `laravel-suspicious-login-rust`, all under `spatie`. Tags also fetches `spatie/laravel-translatable-rust`. Exact immutable revisions are in the manifest/lockfile. The framework and crawler are registry dependencies. Other package handoffs are not dependencies until explicitly integrated here.
