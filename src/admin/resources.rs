use laravel::prelude::*;
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub required: bool,
    pub section: &'static str,
}

const fn field(
    name: &'static str,
    label: &'static str,
    kind: &'static str,
    required: bool,
    section: &'static str,
) -> Field {
    Field {
        name,
        label,
        kind,
        required,
        section,
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct Resource {
    pub slug: &'static str,
    pub table: &'static str,
    pub label: &'static str,
    pub singular: &'static str,
    pub group: &'static str,
    pub fields: &'static [Field],
    pub columns: &'static [&'static str],
    pub searchable: &'static [&'static str],
    pub sort: &'static str,
    pub descending: bool,
}

pub const RESOURCES: &[Resource] = &[
    Resource {
        slug: "posts",
        table: "posts",
        label: "Posts",
        singular: "post",
        group: "Content",
        fields: &[
            field(
                "shared_tweet_url",
                "Tweet URL",
                "url",
                false,
                "Share a tweet",
            ),
            field(
                "shared_tweet_author",
                "Tweet author",
                "text",
                false,
                "Share a tweet",
            ),
            field(
                "shared_tweet_text",
                "Tweet text",
                "textarea",
                false,
                "Share a tweet",
            ),
            field("title", "Title", "text", true, "Post"),
            field(
                "text",
                "Text / optional tweet commentary",
                "markdown",
                false,
                "Post",
            ),
            field(
                "publish_date",
                "Publish date (Europe/Brussels)",
                "datetime-local",
                false,
                "Post",
            ),
            field("tags", "Tags (comma separated)", "tags", false, "Post"),
            field("external_url", "External URL", "text", false, "Meta"),
            field("published", "Published", "checkbox", false, "Meta"),
            field(
                "original_content",
                "Original content",
                "checkbox",
                false,
                "Meta",
            ),
            field(
                "send_automated_tweet",
                "Send automated tweet",
                "checkbox",
                false,
                "Meta",
            ),
            field(
                "submitted_by_user_id",
                "Submitted by",
                "user",
                false,
                "Meta",
            ),
            field(
                "author_twitter_handle",
                "Author Twitter handle",
                "text",
                false,
                "Meta",
            ),
        ],
        columns: &[
            "title",
            "formatted_type",
            "publish_date",
            "published",
            "external_url",
            "original_content",
        ],
        searchable: &["title", "text"],
        sort: "publish_date",
        descending: true,
    },
    Resource {
        slug: "links",
        table: "links",
        label: "Links",
        singular: "link",
        group: "Content",
        fields: &[
            field("title", "Title", "text", false, "Link"),
            field("url", "URL", "url", false, "Link"),
            field("status", "Status", "readonly", false, "Link"),
        ],
        columns: &["title", "status", "created_at"],
        searchable: &["title"],
        sort: "created_at",
        descending: true,
    },
    Resource {
        slug: "ads",
        table: "ads",
        label: "Ads",
        singular: "ad",
        group: "Other",
        fields: &[
            field("text", "Text", "markdown", true, "Ad"),
            field("display_on_url", "Display on URL", "text", false, "Ad"),
            field("starts_at", "Starts at", "date", true, "Ad"),
            field("ends_at", "Ends at", "date", true, "Ad"),
        ],
        columns: &["text", "starts_at", "ends_at"],
        searchable: &[],
        sort: "starts_at",
        descending: true,
    },
    Resource {
        slug: "tags",
        table: "tags",
        label: "Tags",
        singular: "tag",
        group: "Other",
        fields: &[field("name", "Name", "text", true, "Tag")],
        columns: &["name"],
        searchable: &["name"],
        sort: "id",
        descending: false,
    },
    Resource {
        slug: "talks",
        table: "talks",
        label: "Talks",
        singular: "talk",
        group: "Other",
        fields: &[
            field("title", "Title", "text", true, "Talk"),
            field("location", "Location", "text", true, "Talk"),
            field("presented_at", "Presented at", "date", true, "Talk"),
            field("video_link", "Video link", "text", false, "Talk"),
            field("slides_link", "Slides link", "text", false, "Talk"),
            field("joindin_link", "Joind.in link", "text", false, "Talk"),
        ],
        columns: &["title", "location", "presented_at"],
        searchable: &["title", "location"],
        sort: "presented_at",
        descending: true,
    },
    Resource {
        slug: "videos",
        table: "videos",
        label: "Videos",
        singular: "video",
        group: "Other",
        fields: &[
            field("title", "Title", "text", true, "Video"),
            field("text", "Text", "markdown", true, "Video"),
            field("embed", "Embed HTML", "textarea", true, "Video"),
        ],
        columns: &["title"],
        searchable: &[],
        sort: "id",
        descending: false,
    },
    Resource {
        slug: "newsletter-testimonials",
        table: "newsletter_testimonials",
        label: "Testimonials",
        singular: "testimonial",
        group: "Other",
        fields: &[
            field("text", "Text", "textarea", true, "Testimonial"),
            field("author_name", "Author name", "text", true, "Testimonial"),
            field("author_title", "Author title", "text", false, "Testimonial"),
            field("author_url", "Author URL", "url", false, "Testimonial"),
            field("avatar_url", "Avatar URL", "url", false, "Testimonial"),
            field("is_active", "Active", "checkbox", false, "Testimonial"),
            field("sort_order", "Sort order", "number", false, "Testimonial"),
        ],
        columns: &[
            "avatar_url",
            "author_name",
            "text",
            "is_active",
            "sort_order",
        ],
        searchable: &["author_name"],
        sort: "sort_order",
        descending: false,
    },
    Resource {
        slug: "users",
        table: "users",
        label: "Users",
        singular: "user",
        group: "Users",
        fields: &[
            field("name", "Name", "text", true, "User"),
            field("email", "Email", "email", true, "User"),
        ],
        columns: &["name", "email", "created_at"],
        searchable: &["name", "email"],
        sort: "created_at",
        descending: true,
    },
];

pub fn resource(slug: &str) -> laravel::Result<Resource> {
    RESOURCES
        .iter()
        .find(|resource| resource.slug == slug)
        .copied()
        .or_abort(404)
}

pub fn label(column: &str) -> String {
    match column {
        "formatted_type" => "Type".into(),
        "external_url" => "URL".into(),
        "original_content" => "Original".into(),
        "avatar_url" => "Avatar".into(),
        _ => {
            let text = column.replace('_', " ");
            let mut letters = text.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
                .unwrap_or_default()
        }
    }
}
