pub fn edition_number(name: &str) -> i64 {
    name.split_once('#')
        .map(|(_, number)| {
            number
                .trim_start()
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}
