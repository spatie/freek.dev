use crate::{
    http::handlers::posts,
    models::{Post, Talk, Video},
    services::content,
};
use laravel::http::Request;
use laravel::str::Str;
use laravel::view::{View, data, view};

pub async fn archive(request: Request) -> laravel::Result<View> {
    use std::collections::BTreeMap;

    let requested_year = request
        .path()
        .strip_prefix("/archive/")
        .map(|year| {
            if !year.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(laravel::abort(404));
            }
            year.parse::<i16>().map_err(|_| laravel::abort(404))
        })
        .transpose()?;
    let rows = laravel::db::query!(
        "SELECT DISTINCT SUBSTR(CAST(publish_date AS CHAR), 1, 4) AS year FROM posts \
         WHERE published = 1 AND archived = 0 AND publish_date IS NOT NULL ORDER BY year DESC"
    )
    .select()
    .await?;
    let available: Vec<i16> = rows
        .iter()
        .map(|row| Ok(row.try_get::<String>("year")?.parse()?))
        .collect::<laravel::Result<_>>()?;
    let year = requested_year.or_else(|| available.first().copied());
    // The source falls back to the newest three years when the requested year has no posts.
    let start = available
        .iter()
        .position(|entry| Some(*entry) == year)
        .unwrap_or(0);
    let selected: Vec<_> = available.iter().skip(start).take(3).copied().collect();
    let previous_year = selected
        .last()
        .and_then(|last| available.iter().find(|entry| *entry < last))
        .copied();
    let next_year = year
        .and_then(|year| available.iter().find(|entry| **entry > year))
        .copied();
    let mut groups = BTreeMap::<i16, BTreeMap<i8, Vec<serde_json::Value>>>::new();
    for selected_year in selected {
        let start: laravel::time::civil::DateTime =
            format!("{selected_year:04}-01-01T00:00:00").parse()?;
        let end: laravel::time::civil::DateTime =
            format!("{selected_year:04}-12-31T23:59:59.999999999").parse()?;
        let posts = Post::query()
            .filter(Post::published.eq(true))
            .filter(Post::archived.eq(false))
            .filter(Post::publish_date.ge(start))
            .filter(Post::publish_date.le(end))
            .order_by(Post::publish_date.desc())
            .order_by(Post::id.desc())
            .get()
            .await?;
        for post in posts {
            if let Some(date) = post.publish_date {
                groups.entry(selected_year).or_default().entry(date.month()).or_default().push(serde_json::json!({
                    "title": post.title, "path": post.path(), "original": post.original_content,
                    "date": date.strftime("%b %-d").to_string(), "month": date.strftime("%B").to_string(),
                }));
            }
        }
    }
    let years: Vec<_> = groups
        .into_iter()
        .rev()
        .map(|(year, months)| {
            let months: Vec<_> = months.into_values().rev().collect();
            serde_json::json!({"year": year, "months": months})
        })
        .collect();
    Ok(view(
        "blog::archive",
        data! { years, year, previous_year, next_year, path => "/archive" },
    ))
}

pub async fn static_page(request: Request) -> laravel::Result<View> {
    let name = match request.path() {
        "/about" => "blog::about",
        "/advertising" => "blog::advertising",
        "/legal" => "blog::legal",
        _ => return Err(laravel::abort(404)),
    };
    let recent_originals = if request.path() == "/about" {
        posts::articles(
            Post::query()
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .filter(Post::original_content.eq(true))
                .order_by(Post::publish_date.desc())
                .limit(5)
                .get()
                .await?,
        )
        .await?
    } else {
        Vec::new()
    };
    Ok(view(
        name,
        data! { recent_originals, path => request.path(), hide_bio => request.path() == "/about" },
    ))
}

pub async fn music() -> laravel::Result<View> {
    let releases: serde_json::Value =
        serde_json::from_str(include_str!("../../../resources/music.json"))?;
    Ok(view("blog::music", data! { releases, path => "/music" }))
}

pub async fn speaking() -> laravel::Result<View> {
    let talks = Talk::query()
        .order_by(Talk::presented_at.desc())
        .get()
        .await?;
    let mut groups: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
    let timezone = laravel::time::tz::TimeZone::get("Europe/Brussels")?;
    for talk in talks {
        let date = talk.presented_at.to_zoned_datetime(timezone.clone());
        let day = date.day();
        let suffix = match (day % 10, day % 100) {
            (_, 11..=13) => "th",
            (1, _) => "st",
            (2, _) => "nd",
            (3, _) => "rd",
            _ => "th",
        };
        let entry = serde_json::json!({
            "location": talk.location,
            "date": format!("{} {day}{suffix} {}", date.strftime("%b"), date.year()),
            "datetime": date.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            "video_link": talk.video_link, "slides_link": talk.slides_link,
            "joindin_link": talk.joindin_link,
        });
        if let Some((_, entries)) = groups.iter_mut().find(|(title, _)| *title == talk.title) {
            entries.push(entry);
        } else {
            groups.push((talk.title, vec![entry]));
        }
    }
    let groups: Vec<_> = groups
        .into_iter()
        .map(|(title, talks)| serde_json::json!({"title": title, "talks": talks}))
        .collect();
    let videos = Video::query()
        .order_by(Video::created_at.desc())
        .get()
        .await?;
    let videos: Vec<_> = videos
        .into_iter()
        .map(|video| {
            let campaign = format!("video-{}-{}", video.id, video.title.slug());
            serde_json::json!({
                "title": video.title,
                "embed": video.embed.replace("width=\"560\" height=\"315\"", ""),
                "html": content::tagged_html_for_campaign(video.html.as_deref().unwrap_or_default(), &campaign),
            })
        })
        .collect();
    Ok(view(
        "blog::speaking",
        data! { videos, talks => groups, path => "/speaking" },
    ))
}
