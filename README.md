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

### Maintenance without a worker

These commands run synchronously. This port does not add schedules or enable the production scheduler.

| Command | Behavior |
| --- | --- |
| `app:review-post-tags [--dry-run] [--post=ID]` | Review tags on published, nonarchived posts, including posts already tagged. Calls Anthropic even when automatic tagging is disabled; requires its configured key. |
| `app:backup-assets` | Copy new or different-size files from `object-storage` to `backups/assets/`. Never delete backups; report partial failures with a nonzero exit. |
| `app:rewrite-asset-urls [--dry-run] [--post=ID]` | Rewrite existing bucket assets in posts, ads, videos and testimonial avatars to `OBJECT_STORAGE_URL`. Preserve missing files, fonts and timestamps; do not fire model events. |
| `blog:update-external-urls-with-tweet-permalinks` | Fill empty external URLs on tweet posts from embedded Twitter links. |
| `app:repair-oh-dear-seo [--dry-run]` | Apply the targeted PHP SEO repair, archive five posts and remove their search-index entries. Repeat-safe; not a migration. |
| `backup:run [--only-db]`, `backup:clean`, `backup:monitor`, `backup:list` | Create ZIP backups, apply PHP retention and inspect backup health using the native backup package. |
| `app:prune` | Prune native suspicious-login attempts after 365 days and schedule-monitor logs after 30 days, retaining pending pings. |
| `health:check` | Run the endpoint's checks directly and fail on unhealthy results. Local disk usage warns above 90% and fails above 95%; Cloud skips disk usage. |

Use `cargo run -- COMMAND` locally or the deployed application's console entry point. Database backups require the driver's dump executable, such as `mysqldump` for MySQL or `sqlite3` for file-backed SQLite. In-memory SQLite cannot be dumped by a separate process. `BACKUP_DISKS` defaults to `local`; select `backups` explicitly for remote archives. Object assets and backup disks use their separate `OBJECT_STORAGE_*` and `BACKUP_STORAGE_*` settings from `.env.example`, preserving any disks already supplied by the platform. Archive encryption uses `BACKUP_ARCHIVE_PASSWORD` when set. Notification channels remain empty, matching PHP.

PHP scheduled `backup:clean` at 01:00 daily, `backup:run` at 03:00 daily (database-only on Cloud), conditional `app:backup-assets` at 03:30 daily in the background with a 30-minute grace period, model pruning at midnight daily with a 10-minute grace period, and `health:check` every ten minutes with a five-minute grace period. Times use `Europe/Brussels`. Tag review, asset URL rewriting and tweet permalink repair were manual; the PHP SEO repair was a one-off migration.

#### Maintenance rollout

No migration is added by these commands. Production's PHP migration ledger must not be passed to a generic Rust `migrate`. The native pruning commands depend on their existing native package tables; review and approve any missing additive schema separately. Keep the scheduler off and do not start a queue worker.

Before approving a production rollout, test on a writable disposable copy with fake or isolated storage. Review `--dry-run` output for tag, asset URL and SEO changes. Verify a database backup and restore to a disposable database before any approved data repair. For SEO repair, review the targeted post IDs and URLs, run the command explicitly, then clear the response cache and purge the edge after verifying the result. The command deliberately does not purge automatically. Never perform these writes through the protected read-only preview.

Production guest GET pages and feeds use a five-minute edge lifetime and a one-minute browser lifetime. Keep the edge lifetime bounded until live repeated-save checks prove eviction. Session cookies, authorization, draft previews, signed links and account/submission/admin routes bypass caching at the origin. An already-cached public response contains no private data or same-origin form tokens. Verify private-response safety and actual expiry before leaving Cloud's cache strategy enabled.

### Popular posts without a worker

`serve` starts the `popular-posts:refresh` tick immediately and checks again one minute after each invocation finishes. With `ANALYTICS_PROPERTY_ID` configured, it refreshes the latest due 04:00 or 16:00 `Europe/Brussels` slot, including a catch-up after downtime. It calls the same refresh service as `analytics:refresh-popular` directly, not a queued job. The scheduler remains off. Read-only copies and apps without a property ID skip the tick.

Rankings, analytics report caching, completed slots, retry gates and refresh locks explicitly use the database store, even when `CACHE_STORE=memory`. The public blog response cache and all its invalidation paths also use that store, so a command or another replica can invalidate a warmed home page. Unrelated caches still use their configured store. An empty report or provider error leaves the last good ranking until its existing one-day expiry; an empty report completes the slot, while errors retry after five minutes. Competing ticks share that five-minute attempt gate. Commands and legacy jobs use the same three-minute lease; refresh work has a two-minute deadline. Interrupted work can retry after the gate and lease expire.

Successful refreshes record an edge invalidation for the existing retry tick. They do not claim that the edge has already purged. Neither tick wakes a scaled-to-zero server; the next running server catches up the latest slot rather than replaying every missed slot.

Before approving deployment, verify that the existing `rust_cache`, `rust_cache_locks` and `rust_edge_invalidations` tables exist and the database store points at the same shared database on every replica. This change adds no migration and does not alter Cloud settings. Deployment starts only this popular-post tick in addition to the existing edge tick, and moves public origin response caching to the database. Expect a cold public page cache on that transition. Check a real GA4 refresh and the resulting home page on every replica after deployment; loopback provider tests do not verify production credentials or GA permissions.

Do not enable the scheduler for this rollout. Doing so would also run all five existing schedules in Brussels time:

| Schedule | What would run |
| --- | --- |
| Monday 02:00 | `site-search:crawl --sync` on Cloud, a full inline crawl; `site-search:crawl` elsewhere |
| Daily 00:00 | `responsecache:clear`, then request edge invalidation |
| Daily 04:00 and 16:00 | `analytics:refresh-popular` directly, no queue worker |
| Every hour | `newsletter:sync-campaigns` |
| Every ten minutes | `blog:publish-scheduled-posts` |

### Recoverable edge invalidation

Configure `LARAVEL_CLOUD_PURGE_TOKEN` and `LARAVEL_CLOUD_ENVIRONMENT_ID`, or the existing Cloudflare zone/token settings. Content changes record pending invalidations in `rust_edge_invalidations`, inside the content transaction where available. Origin response-cache clearing runs after commit. If recording the intent fails, transactional changes roll back; external purge failures are reported and stay pending without undoing saved content.

The `edge-cache:retry` tick runs only in `serve`, immediately at startup and then five seconds after each invocation finishes. No scheduler or queue worker is required. Read-only copies and configurations without purge credentials do no work. Other schedules, OG capture and queued jobs remain unchanged.

Cloud can silently suppress identical purges within one minute. Each newly dirty target waits 65 seconds; further saves coalesce without postponing that deadline. Each provider has independent persistent state. A successful purge acknowledges only the generation it claimed, so a save during the request remains pending. Requests have a ten-second timeout, a 75-second crash-recovery reservation, and a 65-second cooldown after completion, including errors. Atomic database claims and owner tokens coordinate competing server processes. The table contains no credentials.

Pending work and cooldowns survive restarts, but execution requires a running server. There is no scale-zero wake-up. Origin response-cache storage is shared through the database as described above.

#### Schema-first rollout

Production currently auto-deploys pushes to `main` and has no migration deployment command. Merging therefore requires rollout approval; do not expect deployment to create the table automatically.

1. **Schema first:** review production's pending migrations and approve applying `2026_12_02_000009_create_edge_invalidations` using a migration-only execution of the reviewed build, before replacing the serving app. Verify the table and migration ledger entry. The prior app can keep serving with this empty additive table. Never use fixture or copy commands for this step.
2. **Application second:** authorize deployment. `serve` automatically starts this tick with the existing purge credentials. Do not enable a scheduler or worker or change the five-minute TTL. Check boot health and invalidation-table errors. Deployment/manual purges are outside the tick's coordination; wait out their one-minute suppression window before live checks.
3. **Live checks:** prime an article and listing at the real edge, make two distinct saves within one minute, and verify the latest content after the delayed purge. Save during an in-flight purge and verify a later purge picks it up. Restart with pending work and verify recovery after its reservation expires. Check failed providers remain pending and private routes retain their cache policy. Check every serving replica's origin cache too; edge HTTP success alone does not prove fresh HTML.
4. **Keep the five-minute TTL** until the above evidence supports a separately reviewed one-day lifetime. To back out, use the approved release path to deploy the prior build and leave the additive table intact. Pending work remains, but the prior app will not reconcile it.

OG capture, social posting and AI tagging default to off through `BLOG_OG_CAPTURE_ENABLED`, `BLOG_SOCIAL_ENABLED` and `BLOG_AI_TAGGING_ENABLED`. Keep providers disabled during fixture checks. Capture uses the OG-image package's Cloudflare integration; normal post requests do not capture screenshots. Provider tests use loopback servers and fakes, not real accounts. Existing storage URLs remain readable without adding an upload proxy.

### Automatic post images without a worker

Set `BLOG_OG_RECONCILE_ENABLED=true` to record post-save intent in `rust_post_image_requests` instead of dispatching post-image jobs. Intent commits with the save, including drafts and title edits. Imports that bypass `publication::post_saved` do not request images. Enabling the flag does not backfill historical posts or drain the old queue.

With both `BLOG_OG_RECONCILE_ENABLED=true` and `BLOG_OG_CAPTURE_ENABLED=true`, the server-only `post-images:reconcile` tick runs at startup and five seconds after each invocation. It reads the latest post and prepares the existing card template locally, then calls the package's direct generator. No worker, scheduler, public page fetch, or draft secret is involved. Deleted/archived posts and tweets require no capture. In reconciler mode image requests only serve existing files or return the uncached fallback; visitors never enqueue captures. Missing static-page and newsletter images also remain fallbacks in this mode. Their explicit preheat command still uses the legacy queue.

Row zero holds the shared database lease, so even replicas with process-local caches run only one automatic capture at a time. Each attempt has a two-minute deadline and reserves 140 seconds for crash recovery. A persistent cooldown waits at least 20 seconds after completion, in addition to the package's existing shared capture limit. Provider `RetryAfter` delays pause the reconciler globally, including daily limits; other errors are reported and retry that post after five minutes without blocking other posts. New saves coalesce, and completion acknowledges only the generation claimed. A title edit during capture therefore stays pending. Each attempt reconstructs metadata, so recovery does not depend on a surviving cache entry.

Images keep their content-hashed names. Unchanged titles reuse their existing file; changed titles get a different name. The reconciler never deletes old files. Use the existing persistent OG disk on every serving replica. Pending work and cooldowns survive a restart, but need a running server; ticks cannot wake a scaled-to-zero app. Sharing a post before its capture finishes can still give a social crawler the generic fallback.

#### OG rollout, requiring separate production approval

1. Build the reviewed PR revision without replacing the serving app. Keep both OG flags false. Using that build and the approved production database configuration, run `freek-dev app:migrate-og-requests` once, with no other migrator running. This targeted command applies only `2026_12_02_000010_create_post_image_requests` and records it in the existing PHP migration ledger at the next batch. It requires an existing ledger, does not run any other pending Rust migrations, and can be rerun after interrupted DDL. **Do not run generic `migrate` on production.** Verify the new table's five columns and its single ledger entry before proceeding. The prior app can serve throughout this additive schema change.
2. Authorize the application deployment separately. With the flags still false, deployment alone starts no OG captures. Confirm the configured OG disk still points to the existing persistent disk and retains the manually generated files. The Cloudflare account/token already installed must allow screenshot capture.
3. Enable **both** `BLOG_OG_RECONCILE_ENABLED=true` and `BLOG_OG_CAPTURE_ENABLED=true` together for the new build. This turns on direct automatic capture only for subsequent saves. It does not activate social posting, AI tagging, schedules, workers, or old queued jobs. Do not turn on capture alone: that selects the old queue-backed mode.
4. After approval for a live content check, save a new post, then change its title. Verify both returned OG URLs serve JPEGs after reconciliation, and the old file remains readable. Check persisted pending/completed generations and `post-images:reconcile` errors. Confirm a transient capture failure recovers, and a restart resumes pending work. No production check or setting change is authorized by this plan.
5. To pause captures while retaining new intent, keep reconciliation true and set capture false. To roll back the app, first turn both flags off, deploy the prior approved build, and leave the additive table and all image files intact. Resume with the new build and both flags true; the persisted pending requests are retained.

### Embeddings and related posts

Embeddings power the existing "Keep reading" section, not site search. Both commands run directly to completion without a scheduler or queue worker:

```sh
cargo run -- app:generate-embeddings --dry-run
cargo run -- app:generate-embeddings --limit=10
cargo run -- app:compute-related-posts
```

Generation requires `BLOG_EMBEDDINGS_ENABLED=true` and `OPENAI_API_KEY`. It sends each published, non-archived post's title and HTML-stripped source text to OpenAI, truncated to 32,000 Unicode characters, using `text-embedding-3-small` with 1,536 dimensions, like PHP. OpenAI charges for input tokens; character limits do not guarantee the provider's token limit. `--dry-run` counts selection without API calls or writes, and `--limit` bounds a run. Do not run concurrent generation commands. Failed runs exit nonzero and retain completed embeddings; rerun without `--force` to resume missing posts. `--force` also replaces existing embeddings and incurs those costs again. Automatic generation on save remains disabled, like PHP's commented-out chain.

Related-post computation needs no AI credentials and makes no AI requests. It compares stored vectors for published, non-archived posts, excludes the post itself, and saves five IDs in descending cosine similarity. Equal scores retain newest-publication/ID order. Zero vectors score zero; empty vectors get no related IDs and are excluded as candidates. Invalid or mismatched vectors fail before writes. Existing vectors must come from the same model and dimensions. Computation loads only IDs/vectors once, uses pairwise comparisons, and updates related IDs transactionally without publication, social or tagging side effects. It clears origin response cache and records edge invalidation using the existing server-tick mechanism. Run generation, then computation, to include new posts.

No migration is added. Both commands reuse PHP's `posts.embedding` and `posts.related_post_ids` JSON columns from `2026_02_13_003946_add_embedding_columns_to_posts_table`. Before any approved rollout, verify those columns exist and that the existing Rust cache/edge-invalidation storage rollout has been completed. Do not run the native migration set against production's PHP-only ledger as part of this feature. If either column is absent, stop and prepare a separately reviewed additive schema change. First test a reviewed build against a writable disposable fixture with synthetic data, then approve deployment and any production command separately. Leave generation disabled until an OpenAI budget is agreed; existing vectors can be recomputed without paid API calls. Read-only copy mode blocks both commands. Backing out the application leaves these PHP-compatible JSON values readable by the prior app.

### Asset storage and UTM domains

`ASSETS_ON_OBJECT_STORAGE=true` puts uploads, admin uploads, avatars, fonts and public files in the `object-storage` bucket under `uploads/`, `admin-uploads/`, `avatars/`, `fonts/` and `storage/`. Admin attachments use the `admin-uploads` asset disk. Use `services::assets::disk(name)` for scoped asset writes and URLs; the pinned framework's native disks have no prefix or upload-metadata options. New asset uploads send `Cache-Control: public, max-age=31536000, immutable`. The separate native `backups` disk propagates storage errors.

Attached Cloud disks named `object-storage` and `backups` take precedence over manual credentials. Otherwise configure `OBJECT_STORAGE_ACCESS_KEY_ID`, `OBJECT_STORAGE_SECRET_ACCESS_KEY`, `OBJECT_STORAGE_BUCKET`, `OBJECT_STORAGE_ENDPOINT` and optional `OBJECT_STORAGE_REGION` (default `auto`). Backups use the corresponding `BACKUP_STORAGE_*` variables. These credentials never become global `AWS_*` credentials or affect managed queues. Without a bucket, no S3 disk is registered.

Set `OBJECT_STORAGE_URL` to a public HTTPS origin for cacheable legacy-asset redirects. Without it, enabled assets stream from the authenticated bucket through their original URLs. Fonts always keep same-origin URLs and stream through the app. `ASSETS_ON_OBJECT_STORAGE=false` explicitly keeps assets local, even with a public origin configured. For compatibility with existing Rust deployments, an unset flag still enables the old URL-only redirects when `OBJECT_STORAGE_URL` is set. URL-only font proxying also remains supported.

No new variables are required for the existing OG storage or legacy public-asset redirects. The native Cloud `og-images` disk, its credentials and its `storage/og-images` keys are not changed or inferred from the assets disk. Enabling asset uploads requires an `object-storage` attachment or manual bucket credentials, separate from `og-images`; without object storage enabled, new admin uploads use the local `storage/admin-uploads` directory. This code does not attach buckets or change Cloud settings.

`UTM_TRACKED_DOMAINS` replaces the default domain list with comma-separated hostnames, for example `example.com,spatie.be`. Entries are trimmed and lowercased; each matches itself and its subdomains, never lookalikes. An unset or blank variable keeps the current default; `UTM_TRACKED_DOMAINS=,` disables tagging. The list applies to blog HTML, advertisements, newsletters and social links. Existing `utm_source` values remain untouched.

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

Deployments must preserve the existing APP_KEY, database identity, health secret and storage configuration. A source-only deployment does not authorize migrations, fixture commands, provider activation or new workers. Scheduler, worker, mail, default cache and session choices are explicit environment settings. Public response caching and popular-post state explicitly require the database store; the two server ticks start with `serve` as described above.

`BLOG_READONLY_COPY=1` is only for the separately guarded isolated preview. It blocks account/submission/moderation mutations, provider work and draft previews, forces log mail and memory sessions, and fails public data requests closed until the copy readiness gate is verified. The copy/import scripts are operator tools, not part of application boot. Their test coverage does not authorize a production export or restore.

## Remaining work

The application is runnable, but this is not a claim that every original workflow or every Cloud configuration has been validated.

- Recommendation submission, testimonial submission/avatar conversion and some source CLI, backup and pruning operations remain unported.
- External Mailcoach delivery/template wrapping, the optional Mailgun transport, real social posting, GA4 delivery, capture and AI provider behavior need separate validation. Embedding generation and related-post computation are manual commands; the automatic source chain remains inactive.
- Long-running schedulers/workers, restart recovery, multi-replica storage and the source's detached Cloud crawl lifecycle need operational checks before activation.
- Legacy PHP sessions are not migrated. Full original-schema coverage, remaining SEO/JavaScript details and real media conversions need further checks.
- MCP writes return their saved result when an after-commit callback fails, while pre-commit failures roll back. Editing a published post preserves its publication date unless explicitly changed; publishing now sets the current Brussels time.

The PHP behavior reference for the migration is `spatie/freek.dev` at `1ef00da4b032f18b1356adc1708cf0d12d4fa0c1`.
