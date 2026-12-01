#!/bin/sh
set -eu

[ "${1:-}" = get ] || exit 0
protocol=
host=
path=
while IFS='=' read -r key value; do
    case "$key" in
        protocol) protocol=$value ;;
        host) host=$value ;;
        path) path=$value ;;
    esac
done
[ "$protocol" = https ] && [ "$host" = github.com ] || exit 0
[ -n "${PRIVATE_GITHUB_TOKEN:-}" ] || exit 0
case "${path%.git}" in
    spatie/laravel-og-image-rust|spatie/laravel-package-tools-rust)
        printf 'username=x-access-token\npassword=%s\n\n' "$PRIVATE_GITHUB_TOKEN"
        ;;
    spatie/laravel-markdown-rust|spatie/laravel-tags-rust|spatie/laravel-feed-rust|spatie/laravel-missing-page-redirector-rust|spatie/laravel-site-search-rust|spatie/laravel-responsecache-rust|spatie/laravel-suspicious-login-rust|spatie/laravel-honeypot-rust|spatie/laravel-mailcoach-sdk-rust|spatie/laravel-mailcoach-mailer-rust|spatie/laravel-analytics-rust|spatie/laravel-translatable-rust|spatie/laravel-schedule-monitor-rust)
        printf 'username=x-access-token\npassword=%s\n\n' "$PRIVATE_GITHUB_TOKEN"
        ;;
esac
