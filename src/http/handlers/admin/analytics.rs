use std::collections::HashMap;
use std::time::Duration;

use laravel::prelude::*;
use laravel::view::View;
use serde_json::{Value, json};
use spatie_analytics::{Analytics, Period};

use super::resources::RESOURCES;
use crate::models::Post;

#[laravel::query]
pub struct Filters {
    chart_days: Option<u32>,
    post_days: Option<u32>,
    per_page: Option<usize>,
    page: Option<usize>,
    direction: Option<String>,
}

fn days(value: Option<u32>) -> u32 {
    value
        .filter(|days| [30, 180, 365].contains(days))
        .unwrap_or(30)
}

async fn report(client: Analytics, filters: &Filters) -> laravel::Result<Value> {
    let today = laravel::now()
        .with_time_zone(laravel::time::tz::TimeZone::get("Europe/Brussels")?)
        .date();
    let period = |days: u32| {
        Period::days(u64::from(days), today).map_err(|error| laravel::Error::new(500, error))
    };
    let overview = client
        .fetch_total_visitors_and_page_views(period(30)?, 31, 0)
        .await
        .map_err(|error| laravel::Error::new(502, error))?;
    let views: u64 = overview.iter().map(|day| day.screen_page_views).sum();
    let visitors: u64 = overview.iter().map(|day| day.active_users).sum();
    let chart = client
        .fetch_total_visitors_and_page_views(
            period(days(filters.chart_days))?,
            days(filters.chart_days) + 1,
            0,
        )
        .await
        .map_err(|error| laravel::Error::new(502, error))?;
    let mut chart = chart;
    chart.sort_by_key(|day| day.date);
    let maximum = chart
        .iter()
        .map(|day| day.screen_page_views.max(day.active_users))
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    let points = |users| {
        chart
            .iter()
            .enumerate()
            .map(|(index, day)| {
                format!(
                    "{:.1},{:.1}",
                    index as f64 * 900.0 / chart.len().saturating_sub(1).max(1) as f64,
                    180.0
                        - (if users {
                            day.active_users
                        } else {
                            day.screen_page_views
                        }) as f64
                            * 170.0
                            / maximum
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let published = Post::query()
        .filter(Post::published.eq(true))
        .filter(
            Post::publish_date.ge(laravel::now()
                .checked_sub(30.days())?
                .with_time_zone(laravel::time::tz::TimeZone::get("Europe/Brussels")?)
                .datetime()),
        )
        .count()
        .await?;
    let pages = client
        .fetch_most_visited_pages(period(days(filters.post_days))?, 200, 0)
        .await
        .map_err(|error| laravel::Error::new(502, error))?;
    let mut counts = HashMap::<i64, u64>::new();
    for page in pages {
        let url = if page.full_page_url.contains("://") {
            page.full_page_url
        } else {
            format!("https://{}", page.full_page_url)
        };
        if let Some(id) = url::Url::parse(&url).ok().and_then(|url| {
            url.path()
                .trim_start_matches('/')
                .split_once('-')?
                .0
                .parse::<i64>()
                .ok()
        }) {
            *counts.entry(id).or_default() += page.screen_page_views;
        }
    }
    let ids: Vec<_> = counts.keys().copied().collect();
    let mut posts = if ids.is_empty() {
        Vec::new()
    } else {
        Post::query()
            .filter(Post::id.is_in(&ids))
            .filter(Post::published.eq(true))
            .get()
            .await?
    };
    posts.sort_by_key(|post| std::cmp::Reverse(counts[&post.id]));
    posts.truncate(50);
    if filters.direction.as_deref() == Some("asc") {
        posts.reverse();
    }
    let count = posts.len();
    let per_page = filters
        .per_page
        .filter(|size| [10, 25, 50].contains(size))
        .unwrap_or(10);
    let page = filters.page.unwrap_or(1).clamp(1, 5);
    let post_rows: Vec<_> = posts.into_iter().enumerate().skip((page-1)*per_page).take(per_page).map(|(index,post)| json!([index+1,{"text":post.title,"url":post.path()},counts[&post.id],if post.shared_tweet_url.is_some() {"Tweet"} else if post.original_content {"Original"} else {"Link"}])).collect();
    let referrers: Vec<_> = client
        .fetch_top_referrers(period(30)?, 20, 0)
        .await
        .map_err(|error| laravel::Error::new(502, error))?
        .into_iter()
        .map(|row| {
            let text = if row.page_referrer.is_empty() {
                "(direct)".into()
            } else {
                row.page_referrer
            };
            let url = super::safe_url(&text).unwrap_or_default();
            json!([{"text":text,"url":url},row.screen_page_views])
        })
        .collect();
    let countries: Vec<_> = client
        .fetch_top_countries(period(30)?, 15, 0)
        .await
        .map_err(|error| laravel::Error::new(502, error))?
        .into_iter()
        .map(|row| json!([row.country, row.screen_page_views]))
        .collect();
    Ok(
        json!({"views":views,"visitors":visitors,"average":(views as f64/30.0).round() as u64,"published":published,"view_points":points(false),"user_points":points(true),"chart":chart,"posts":post_rows,"referrers":referrers,"countries":countries,"count":count,"page":page,"per_page":per_page,"has_more":page*per_page<count}),
    )
}

pub async fn index(Query(filters): Query<Filters>) -> laravel::Result<View> {
    render(filters, false).await
}

pub async fn dashboard(Query(filters): Query<Filters>) -> laravel::Result<View> {
    render(filters, true).await
}

async fn render(filters: Filters, dashboard: bool) -> laravel::Result<View> {
    let result = async {
        let config = laravel::config();
        let client = laravel::container::resolve::<Analytics>().await?;
        let client = (*client).clone().with_cache(
            laravel::cache::store(&config.cache.default)?,
            Duration::from_secs(3600),
        );
        report(client, &filters).await
    }
    .await;
    let (report, unavailable) = match result {
        Ok(report) => (report, false),
        Err(error) => {
            laravel::report(error);
            (
                json!({"views":0,"visitors":0,"average":0,"published":0,"chart":[],"posts":[],"referrers":[],"countries":[],"page":1,"per_page":10,"has_more":false}),
                true,
            )
        }
    };
    Ok(view(
        "blog::admin.analytics",
        data! { resources => RESOURCES, report, unavailable, chart_days => days(filters.chart_days), post_days => days(filters.post_days), direction => if filters.direction.as_deref() == Some("asc") { "asc" } else { "desc" }, dashboard },
    ))
}
