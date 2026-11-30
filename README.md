# Freek.dev application

Private, incomplete migration of the public blog to `laravel-rust =0.1.0`. Rust 1.100.1 is pinned in `rust-toolchain.toml`; templates are embedded in the application binary. This repository must stay private. Cargo publication is disabled. Nothing here authorizes a deployment or access to production data.

The behavior reference is `spatie/freek.dev` at `1ef00da4b032f18b1356adc1708cf0d12d4fa0c1`. The original blog's CSS, assets and page copy are retained where translated. Filament resources, pages and widgets are excluded from this migration phase, not their underlying publishing/newsletter/analytics behavior.

## Run locally

Git dependencies and immutable revisions are listed in `Cargo.toml` and `Cargo.lock`. Where authenticated access is needed, use your normal Git credential manager; never put a token in a manifest or repository file. Existing CI and Cloud credential handling remains unchanged pending a complete Git-source access audit.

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

The pinned Mailcoach transport is registered as `mailcoach`. Select it explicitly with `MAIL_MAILER=mailcoach`, `MAILCOACH_DOMAIN` (hostname or absolute HTTP(S) origin), `MAILCOACH_TOKEN`, and the native `MAIL_FROM_ADDRESS`/`MAIL_FROM_NAME` settings. These transactional credentials are separate from `MAILCOACH_API_TOKEN` for the newsletter SDK. Configuration is lazy, so local log-mail fixtures need neither token. Native queued mail makes up to three attempts for transient failures with 10-second/one-minute backoffs; permanent provider rejection enters failed jobs immediately. SQLite worker tests cover acceptance, permanent rejection and retry exhaustion; the source-schema MySQL test delivers reset, verification and unusual-login messages to a loopback fixture. No external email has been sent. The source's optional Mailgun transport is not implemented.

Registration opt-in uses `MAILCOACH_API_TOKEN`, `MAILCOACH_API_ENDPOINT` (the existing blog setting; SDK `MAILCOACH_ENDPOINT` also works), and `MAILCOACH_EMAIL_LIST_UUID`. The SDK is resolved only by the opt-in worker. It never skips newsletter confirmation. Do not configure real provider credentials for fixture validation.

`newsletter:sync-campaigns` imports sent `freek.dev newsletter` campaigns through the SDK, follows pagination and skips existing UUIDs. It stores the source name, slug, edition, sent date and web-view HTML. Imports invalidate response caching and queue an edge purge, even when a later upstream page fails; the command still exits unsuccessfully for that upstream failure. This avoids stale public content after partial imports. It never creates or sends campaigns. Fixture checks use only loopback Mailcoach responses.

`newsletter:generate` creates a Mailcoach draft through the SDK using the original list/sender/template fields and embedded newsletter Markdown. It follows the source's first-page/default campaign ordering, including draft predecessors. Recent posts begin the day after that campaign's creation date in its original offset; the end date uses Brussels time. Original articles sort first, followed by external links, with PHP articles last within each group. Tweets, approved community links not already used by any post, and the previous year's two-week window retain their separate sections. The command never sends, schedules, imports or queues a campaign. Tests use loopback responses and disposable SQLite/MySQL data, including date boundaries, exclusions and API failures. Desktop/touch previews cover populated and empty generated bodies, not Mailcoach's wrapper or email-client delivery.

`analytics:refresh-popular` uses the pinned analytics package to fetch 200 GA4 URL rows from 30 Brussels calendar days ago through today, inclusive. It combines renamed slugs/query variants by post ID, ranks published posts by summed views, and keeps the first 50 IDs for 24 hours. Public reads exclude archived/unpublished posts and never call Google. A successful nonempty refresh invalidates cached HTML and queues an edge purge. Empty reports and provider failures preserve the last good IDs until their original expiry. The queued `FetchPopularPosts` job reports failures and still queues the purge; provider errors fail the CLI instead. The homepage's first page shows up to eight entries in the original desktop sidebar. The native scheduler dispatches the job at 04:00 and 16:00 Brussels time; monitoring measures dispatch, not worker completion.

The native scheduler also registers midnight `responsecache:clear`, hourly `newsletter:sync-campaigns`, and Monday 02:00 `site-search:crawl`, all in `Europe/Brussels`. Successful scheduled cache clearing queues an edge purge and leaves other cache namespaces alone. The crawl uses the source's overlap lock and ten-minute grace outside Cloud; final `LARAVEL_CLOUD=1` configuration selects inline `--sync` execution and 45-minute grace. Non-Cloud crawls use the native database queue with a 30-minute job timeout. These are four implemented operations, not a complete translation of `routes/console.php`. No health, publishing, backup or pruning stubs are scheduled. The source's detached Cloud background execution and long-running process lifecycle remain unverified.

The schedule-monitor dependency uses `rust_monitored_scheduled_tasks` and `rust_monitored_scheduled_task_log_items` for its migrations, registry, native events and reads. Original PHP monitor tables are not converted or reused. Run `migrate` and `schedule-monitor:sync` before a local `schedule:run`. The isolated Cloud test app's scheduler remains disabled; adding registrations does not authorize activating it.

`site-search:crawl --sync` crawls immediately; without `--sync`, the command queues the crawl. Local/testing environments can explicitly set `SITE_SEARCH_ALLOW_PRIVATE_NETWORKS=true` to crawl a loopback preview. Production and staging ignore that opt-in and retain the crawler's private-network protection. Tests use loopback HTML with the actual crawler, index, queue worker and public search handler, including ignored-root link discovery, selector/header exclusions and title-suffix removal. No external site is crawled by the tests.

Post pages retain the original Keep reading block. The first five stored related IDs are filtered for published/non-archived posts and kept in their stored order. They are followed by the first five popular posts, excluding the current post and duplicates, with five links maximum overall. Both source limits apply before filtering, so missing/private entries can leave fewer than five links. Reading times count words in the raw body after stripping HTML, as in the PHP presenter. SQLite HTTP and imported-source MySQL checks cover these reads; populated/empty desktop and touch previews use synthetic posts.

Shared tweets retain escaped author/text snapshots and local post-title links. The external widget loads once per page, after page load and only near a visible snapshot. If X is unavailable, the snapshot and outbound link remain usable. Post pages include description, tag and Brussels publication metadata, original-article reading time, the source newsletter block and sharing actions. Copy-link feedback follows the clipboard result, including denial; it does not claim success before writing. Desktop and coarse-touch Chromium checks exercise clipboard success/denial, lazy widget loading and source snapshots without submitting the newsletter form or contacting X.

The typography stylesheet loads after the page's load event. The existing system-font stack remains readable if that service stalls or fails. This deliberately avoids making the external font service a prerequisite for rendering or navigation.

GA4 configuration accepts the source `ANALYTICS_PROPERTY_ID` and base64-encoded `ANALYTICS_SERVICE_ACCOUNT_CREDENTIALS`, or the source credential file `storage/app/analytics/service-account-credentials.json`. `ANALYTICS_SERVICE_ACCOUNT_PATH` can select another local file. The client resolves lazily, so ordinary public reads need no credentials. Report responses are cached for an hour. Tests use a synthetic signing key and loopback OAuth/report endpoints; no real Google property has been queried.

Use `CACHE_STORE=database` for separate web/worker processes. The additive migration creates `rust_cache` and `rust_cache_locks`, with native timestamps/payloads isolated from PHP's `cache`/`cache_locks`. The database-store configuration fixes these native table names and retains connection settings. The local example selects this shared store; an existing memory-store deployment must opt in after migrations. A memory store remains suitable for isolated tests but cannot share rankings, response-cache invalidations or throttle state between processes. The source-schema test uses a queued refresh and a second application instance sharing the database, checks locking and leaves a binary PHP-cache sentinel untouched. The week-long HTML response cache can outlive the ranking key if refreshes/purges stop; ranking expiry is not an HTML-cache expiry guarantee.

Edge purging uses `LARAVEL_CLOUD_PURGE_TOKEN` and `LARAVEL_CLOUD_ENVIRONMENT_ID` (or `LARAVEL_CLOUD_ENV_UUID`), and/or `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ZONE_ID`. Unconfigured providers are skipped. Both configured providers are attempted, with two attempts for connection errors, 429 and 5xx responses. Permanent errors do not retry. Failures reach the native error reporter/log but do not fail the job or undo imports. These paths are tested with HTTP fakes, not real edge credentials.

Native sessions use `freekdev_rust_session`, `storage/framework/rust-sessions`, or the `rust_sessions` database table. Freek explicitly chose not to migrate PHP sessions/cookies/remember-me state; existing users sign in again. Existing accounts, bcrypt hashes and APP_KEY-backed signed links remain supported. Apply the additive native-storage migrations with the framework's `migrate` command before using database sessions/queues, login monitoring or search. Native package tables differ from the PHP tables; the migrations call the packages' real schema APIs. Do not point native workers at PHP job payloads; drain PHP queues before a future cutover. No production migration or drain has been performed.

## Current implementation

- Real framework HTTP routing, typed ORM models, MySQL/SQLite drivers, embedded MiniJinja templates and Vite/Tailwind assets.
- Homepage/originals pagination, topics/tag filtering, ID-based post routes, secret draft previews and archived direct access with search-exclusion headers.
- Archive navigation over three available years, grouped by month, including the source's fallback for unavailable years and its newer/older links.
- Music's thirteen-release catalog and original streaming links, speaking videos/lazily loaded embeds and grouped talks, ten-post demo pagination, and the fixed-ID Uses page with its original missing-post state. Post navigation filters private/archived neighbors and retains the source's Uses/external/archived canonical rules. `resources/music.json` is generated from the reference `Releases::all()`; artwork keeps `/uploads/media/music/` paths, but original uploads are not in the source checkout and have not been imported.
- Three Atom feeds with numeric IDs, canonical links, original/PHP selection and empty-collection metadata.
- Dynamic old-slug/database redirects and explicit historical redirects.
- Trusted-editorial Markdown rendering, excerpts and outbound UTM processing. Untrusted community descriptions are escaped, not passed through the editorial renderer.
- Native login/logout, registration with Honeypot, verification resend and signed verification, database-backed single-use password resets, guest redirects, PHP bcrypt/HMAC fixtures, suspicious-login recording/device-cookie middleware. Registration checks HIBP in production using only a five-character SHA-1 prefix.
- Mailcoach SDK provider and durable registration opt-in job, tested against a loopback HTTP fixture. New accounts remain unverified/non-admin; opting out produces no subscription request.
- Source-schema import tests and Brussels civil `publish_date` handling, including independently PHP-generated winter/summer/day-boundary/DST-gap/fold expectations.
- Response caching on stateless listings/feeds, with namespace invalidation. Session/form routes are not put behind response-cache middleware.
- Site-search package integration, ranked post-ID deduplication, stale/private record filtering, queued/inline crawl CLI and native weekly scheduling. Loopback application checks exercise actual crawling and public search results; real-site completeness remains unverified.
- Community listing, verified-user ordinary link form, duplicate validation, queued moderation mail, signed approve/reject routes and idempotent approval. Approve-and-create-post is not implemented yet.
- Newsletter landing/latest edition, archive/detail and confirmation/already-subscribed/dislike/testimonial-thanks pages, plus about/advertising/legal pages. Campaign cards retain the source's From/Date/Subject treatment, with script-disabled sandboxed mail and content-height resizing. The existing newsletter subscription form still targets the source Mailcoach endpoint; local validation never submits it.
- Newsletter campaign synchronization and durable edge-cache purge jobs, including repeated imports, transient/permanent edge errors and partial-upstream-failure cache invalidation.
- Newsletter draft generation with source content selection, ordering, tweet presentation and newsletter UTM links. No real campaign has been created or sent.
- Native Mailcoach transactional transport registration, with database-worker acceptance/rejection/retry-exhaustion checks against local HTTP fixtures.
- Popular-post analytics aggregation, last-good ranking cache, refresh command/job, first-page desktop sidebar and post-page related/popular recommendations, with isolated native database caching for web/worker sharing.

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

The guard permits only `127.0.0.1` and the disposable name prefix, and refuses a nonempty database before importing `database/source/mysql-schema.sql` and the 42 DDL statements generated by executing every retained source PHP migration. It then runs HTTP, PHP date, imported bcrypt/reset-token, native database-session and queue-worker checks, including search and registration/login monitoring. It also runs `migrate --force` twice over the first fixture deployment's unrecorded native session/queue tables to check additive upgrade and repeat safety. Use `mysql://` for MySQL and `mariadb://` for MariaDB; their upsert dialects differ. See `tests/fixtures/README.md` for provenance. This is selective behavior coverage, not proof that all blog workflows work on the existing schema.

The workflow builds assets, formats/lints, runs the HTTP suite and explicitly executes the MySQL check against MySQL 8.4. It reads the **repository Actions secret** `SPATIE_GITHUB_TOKEN` only during locked Cargo fetching through a temporary GitHub credential helper. Later Cargo steps run offline. It does not clone the PHP blog, private framework-copy or Cloud smoke app. Hosted CI must run before any green-CI claim.

## Isolated Cloud test app

Freek authorized a separate `freek-dev-rust` Laravel Cloud application for fixture-only testing. This does not authorize deploying the original site, using production data or changing its domain. The app uses the private repository's `private-blog-checkpoint` branch, native Rust runtime, Rust 1.100.1 and embedded templates. The build command is `sh scripts/cloud-build.sh`; the start command is `freek-dev serve`. Cloud places the executable on PATH at runtime, not under `target/release`.

The build compiles Vite assets and fetches locked private dependencies using a read-only `PRIVATE_GITHUB_TOKEN` Cloud variable. `scripts/git-credential.sh` returns it only for explicitly allowlisted GitHub HTTPS package repositories, without writing a credential file. Never put the token in a dependency URL or logs. Hosted CI and the isolated Cloud build have fetched and compiled the exact mailer `b1810e0` and analytics `d0638dd` pins. The new schedule-monitor pin has not been deployed. No credential scopes are changed by this repository.

The test environment has one `flex-512mb` app replica in Frankfurt and a new private `mysql-flex-512mb` MySQL 8.4 cluster with 5 GiB storage. Attach its `freek_migration_test_cloud` database so Cloud supplies `DATABASE_URL`. Disable push-to-deploy, deploy hooks and app/database hibernation. Set startup/readiness probes to `/up` on port 8080, disable the scheduler, and add one colocated Custom background process running `freek-dev queue:work database --sleep=1`. This is not a PHP worker preset or Cloud managed queue. Disable edge caching and indexing for the fixture site.

Use production mode with debug off, the exact HTTPS `APP_URL`, a newly generated `APP_KEY`, `LARAVEL_CLOUD=1`, `DB_MAX_CONNECTIONS=5`, `SESSION_DRIVER=database`, `SESSION_SECURE_COOKIE=true`, `QUEUE_CONNECTION=database`, `CACHE_STORE=database`, `MAIL_MAILER=log`, `LOG_CHANNEL=stderr`, and `LOG_FORMAT=json`. Leave provider credentials unset. The test site is not an external-mail delivery test; do not subscribe test users to the real newsletter.

The first deployment alone uses `BLOG_CLOUD_FIXTURES=1` and deploy command `freek-dev fixtures:cloud && freek-dev migrate --force`. The fixture command requires the Cloud flag, MySQL driver, exact disposable database name and **zero existing tables** before importing the retained source dump/migration fixture. It adds native session/queue/package storage and three synthetic posts, but no accounts. It refuses repeated imports rather than dropping data. After initialization, set `BLOG_CLOUD_FIXTURES=0` and use only `freek-dev migrate --force` as the deploy command. The native migrations preserve their existing fixture tables and record the baseline, so the first deployed checkpoint can be upgraded without resetting its synthetic accounts or queued jobs.

`/up` proves boot health, not database or worker readiness. Verify rendered listings, post/feed queries, auth/session requests and actual queued-job processing separately. This test app is not evidence that the remaining workflows below work on Cloud.

The isolated deployment of `33d2316` passed a 28-check live HTTP matrix plus Chromium Pixel 7 touch-emulated registration, mismatch, login, secure native-session replay, verification resend and password-reset requests. Its additive cache migration produced native JSON records and timestamp expirations in MySQL. A separate CLI pause wrote the database-cache control flag; an HTTP reset then queued one synthetic mail job that the existing persistent worker left pending. Continuing the queue removed the flag and the same worker drained the job, leaving zero pending/failed jobs. This exercises cache sharing and the deployed worker without starting a one-off worker. No provider credentials or external-mail delivery were used. Later route work needs its own deployment validation.

Deployment `depl-a35a3164-cb0d-4624-a336-c42ffccdea77` installed the font-only fix `530a20f` at 2026-11-30 22:29:49 UTC. Only the blog response-cache namespace was invalidated. Fresh unmodified desktop Chromium reached load in 791 ms and Pixel 7 touch emulation in 436 ms while the typography request remained pending; post/login loads and all 28 HTTP checks passed. An independent browser repeated the root check in 700 ms. This resolves the reproduced font-loading stall, not the remaining migration work. Cloud scheduling stays disabled.

## Remaining work

This is a testable partial application, not a completed conversion or a Laravel Cloud support claim.

- **Database:** extend original-schema tests to every newly migrated workflow. `database/source` and `tests/fixtures/mysql-source-additions.sql` include DROP statements and are disposable test inputs, not safe production migrations. Native database cache isolation and web/worker sharing have local and isolated-Cloud checks, not production-data validation.
- **Authentication and tokens:** admin authorization/health reporting and Sanctum tokens remain. Legacy sessions are deliberately not migrated. Native database-session reset invalidation and cookie/hash/signature behavior have targeted tests, not a blanket security certification.
- **Public pages:** newsletter positive-feedback/share page and recommendation form, remaining post/series behavior, advertising selection, remaining SEO/OG-image metadata and original JavaScript behaviors. Newsletter archive/detail still need all source signup/SEO/testimonial presentation. Profile-page checks use synthetic local artwork/video; original uploads and external video-provider behavior are not validated.
- **Public submissions:** testimonial form/avatar upload and signed moderation, link approve-and-create-post, complete mail content and failure paths. Log-mail and loopback Mailcoach transport delivery are exercised, including reset-mail retry exhaustion; SDK opt-in retry/exhaustion and external delivery remain. Source link submission validation is retained, but concurrent duplicate-URL submission has no database uniqueness guarantee.
- **Publishing and operations:** one application-owned save/publish path, scheduled publishing, remaining source CLI/jobs, social posting, publishing-triggered cache/Cloudflare invalidation, backups, health checks and pruning. Four implemented operations now use the native scheduler and isolated monitor storage. Full schedule coverage, detached Cloud crawl execution, long-running lifecycle and real Oh Dear delivery remain unverified. No fixed-UTC substitute or partial publishing substitute is exposed.
- **Newsletter and mail:** SDK registration, registration opt-in, archive synchronization, draft generation and Mailcoach transactional transport registration are implemented; no real provider actions have run. Mailcoach template-wrapper rendering, external email delivery and the optional Mailgun transport remain unverified/unimplemented.
- **Analytics and AI:** remaining non-UI analytics reports, real-provider validation, Anthropic tagging, OpenAI embeddings and related-post computation. Stored related-post rendering, popular-post URL aggregation/stale fallback, native scheduled dispatch and lazy GA4 registration are implemented.
- **Storage and images:** existing object-storage/media paths, testimonial avatar conversions, OG-image package/templates/rate-limit/queue integration, real capture and failure handling.
- **MCP:** authenticated `/mcp/posts` transport, original nine tool schemas/behavior, Sanctum SHA-256 token lookup/expiry, admin checks and throttling. The endpoint is not implemented rather than exposed without security.
- **Deployment validation:** isolated Cloud HTTP/auth/search, native database cache, persistent-worker pause/resume and log-mail processing are exercised, with evidence tracked in the app thread. Object storage, external providers, long scheduler processes, restart/recovery and multi-replica behavior remain unverified. The separate smoke app is not proof of these blog workflows.

## Dependency sources

Twelve direct Git repositories are pinned: `laravel-markdown-rust`, `laravel-tags-rust`, `laravel-feed-rust`, `laravel-missing-page-redirector-rust`, `laravel-site-search-rust`, `laravel-responsecache-rust`, `laravel-suspicious-login-rust`, `laravel-honeypot-rust`, `laravel-mailcoach-sdk-rust`, `laravel-mailcoach-mailer-rust`, `laravel-analytics-rust`, and `laravel-schedule-monitor-rust`, all under `spatie`. Tags also fetches `spatie/laravel-translatable-rust`. Exact immutable revisions are in the manifest/lockfile. The framework and crawler are registry dependencies. Other package handoffs are not dependencies until explicitly integrated here. The redirector uses Cargo package `spatie-laravel-missing-page-redirector` while retaining the Rust import `spatie_missing_page_redirector`; its optional config and events are not enabled by the app.
