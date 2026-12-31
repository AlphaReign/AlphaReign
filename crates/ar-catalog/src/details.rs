//! What the library is sorted and filtered by: rating, age rating, genres and people.

use ar_db::rusqlite::{self, params};
use serde_json::Value;

use crate::{Catalog, CatalogError, CatalogResult, now};

/// People kept of the cast: enough to find a film by an actor, not every extra.
const CAST: usize = 20;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Details {
    pub rating: Option<f64>,
    pub age_rating: Option<String>,
    pub age: Option<i64>,
    pub genres: Vec<String>,
    /// (TMDB id, name, role)
    pub people: Vec<(i64, String, &'static str)>,
}

/// The age a rating is for, from its text. None when it says nothing ("NR", "Unrated").
pub fn age_of(rating: &str) -> Option<i64> {
    let r = rating.trim().to_ascii_uppercase();
    Some(match r.as_str() {
        "G" | "U" | "TV-Y" | "TV-G" | "AL" | "TP" | "ALL" => 0,
        "TV-Y7" | "TV-Y7-FV" => 7,
        "PG" | "TV-PG" => 8,
        "TV-14" => 14,
        "M" => 15,
        "R" | "TV-MA" => 17,
        "X" | "R18+" => 18,
        _ => {
            // "PG-13", "NC-17", "12A", "MA15+", "FSK 16", "0".
            let digits: String =
                r.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
            return digits.parse().ok().filter(|a| *a <= 21);
        }
    })
}

/// The rating of the first of these countries that has one with an age, else of any country.
fn pick_rating(all: Vec<(String, String)>) -> Option<String> {
    let of = |country: &str| all.iter().find(|(c, r)| c == country && age_of(r).is_some());
    ["US", "GB", "DE"]
        .iter()
        .find_map(|c| of(c))
        .or_else(|| all.iter().find(|(_, r)| age_of(r).is_some()))
        .map(|(_, r)| r.clone())
}

/// Read TMDB's answer for a movie (with credits and release_dates) or a series (with credits and
/// content_ratings).
pub fn read(series: bool, v: &Value) -> Details {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let ratings: Vec<(String, String)> = if series {
        list(&v["content_ratings"]["results"])
            .iter()
            .filter_map(|r| Some((text(&r["iso_3166_1"])?, text(&r["rating"])?)))
            .collect()
    } else {
        // Prefer Theatrical (3), then Limited (2), Digital/Physical (4/5), Premiere (1), and TV (6) last.
        let mut typed: Vec<(u8, String, String)> = list(&v["release_dates"]["results"])
            .iter()
            .flat_map(|c| {
                let country = text(&c["iso_3166_1"]).unwrap_or_default();
                list(&c["release_dates"]).into_iter().filter_map(move |d| {
                    let cert = d["certification"].as_str().map(str::trim).filter(|s| !s.is_empty())?.to_string();
                    let rank = match d["type"].as_u64() {
                        Some(3) => 0,
                        Some(2) => 1,
                        Some(4 | 5) => 2,
                        Some(1) => 3,
                        Some(6) => 5,
                        _ => 4,
                    };
                    Some((rank, country.clone(), cert))
                })
            })
            .collect();
        typed.sort_by_key(|(rank, _, _)| *rank);
        typed.into_iter().map(|(_, country, cert)| (country, cert)).collect()
    };
    let age_rating = pick_rating(ratings);
    let person = |p: &Value, role: &'static str| Some((p["id"].as_i64()?, text(&p["name"])?, role));
    let mut people: Vec<_> = list(&v["credits"]["cast"]).iter().take(CAST).filter_map(|p| person(p, "cast")).collect();
    people.extend(
        list(&v["credits"]["crew"]).iter().filter(|p| p["job"] == "Director").filter_map(|p| person(p, "director")),
    );
    people.extend(list(&v["created_by"]).iter().filter_map(|p| person(p, "creator")));
    Details {
        rating: v["vote_average"].as_f64().filter(|_| v["vote_count"].as_i64().unwrap_or(0) > 0),
        age: age_rating.as_deref().and_then(age_of),
        age_rating,
        genres: list(&v["genres"]).iter().filter_map(|g| text(&g["name"])).collect(),
        people,
    }
}

impl Catalog {
    /// Titles without these details, or with old ones: those with a file first.
    pub fn titles_without_details(&self, limit: i64) -> CatalogResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.id FROM title t LEFT JOIN title_details d ON d.title_id = t.id
              WHERE t.kind IN ('movie', 'series') AND coalesce(d.fetched_at, 0) < ?1 - 86400 * 30
                AND EXISTS (SELECT 1 FROM external_id e WHERE e.title_id = t.id AND e.source IN ('tmdb_movie', 'tmdb_tv'))
              ORDER BY EXISTS (SELECT 1 FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
                                WHERE i.title_id = t.id) DESC,
                       coalesce(d.fetched_at, 0), t.id
              LIMIT ?2",
        )?;
        let ids = stmt.query_map(params![now(), limit], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Fetch and keep what the library is sorted and filtered by.
    pub async fn fetch_details(&self, title_id: i64) -> CatalogResult<()> {
        let (kind, tmdb_id): (String, i64) = {
            let conn = self.db.read()?;
            conn.query_row(
                "SELECT t.kind, CAST(e.value AS INTEGER) FROM title t JOIN external_id e ON e.title_id = t.id
                    AND e.source = CASE t.kind WHEN 'series' THEN 'tmdb_tv' ELSE 'tmdb_movie' END
                  WHERE t.id = ?1",
                [title_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| CatalogError::Invalid("The title has no TMDB id.".into()))?
        };
        let series = kind == "series";
        let found = match self.tmdb().ratings_and_people(series, tmdb_id).await {
            Ok(answer) => read(series, &answer),
            // Gone at TMDB: noted, so it is not asked for at every run.
            Err(CatalogError::NotFound(_)) => return self.save_details(title_id, None),
            Err(e) => return Err(e),
        };
        self.save_details(title_id, Some(&found))
    }

    /// `None` only notes that they were asked for, and leaves what is there.
    pub fn save_details(&self, title_id: i64, d: Option<&Details>) -> CatalogResult<()> {
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        let Some(d) = d else {
            tx.execute(
                "INSERT INTO title_details (title_id, fetched_at) VALUES (?1, ?2)
                 ON CONFLICT(title_id) DO UPDATE SET fetched_at = excluded.fetched_at",
                params![title_id, now()],
            )?;
            tx.commit()?;
            return Ok(());
        };
        tx.execute(
            "INSERT INTO title_details (title_id, rating, age_rating, age, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(title_id) DO UPDATE SET rating = excluded.rating, age_rating = excluded.age_rating,
               age = excluded.age, fetched_at = excluded.fetched_at",
            params![title_id, d.rating, d.age_rating, d.age, now()],
        )?;
        tx.execute("DELETE FROM title_genre WHERE title_id = ?1", [title_id])?;
        for g in &d.genres {
            tx.execute("INSERT OR IGNORE INTO title_genre (title_id, name) VALUES (?1, ?2)", params![title_id, g])?;
        }
        tx.execute("DELETE FROM title_person WHERE title_id = ?1", [title_id])?;
        for (place, (id, name, role)) in d.people.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO title_person (title_id, person_id, name, role, place) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![title_id, id, name, role, place as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ratings_become_ages() {
        for (r, age) in [
            ("PG-13", Some(13)),
            ("NC-17", Some(17)),
            ("R", Some(17)),
            ("TV-Y7", Some(7)),
            ("TV-MA", Some(17)),
            ("12A", Some(12)),
            ("0", Some(0)),
            ("PG", Some(8)),
            ("NR", None),
            ("Unrated", None),
            ("", None),
        ] {
            assert_eq!(age_of(r), age, "{r}");
        }
    }

    #[test]
    fn a_movie_is_read_with_the_american_rating_first() {
        let d = read(
            false,
            &json!({
                "vote_average": 7.5, "vote_count": 10, "genres": [{"id": 1, "name": "Comedy"}],
                "credits": {"cast": [{"id": 5, "name": "Ana"}], "crew": [{"id": 6, "name": "Bo", "job": "Director"}, {"id": 7, "name": "Cy", "job": "Editor"}]},
                "release_dates": {"results": [
                    {"iso_3166_1": "DE", "release_dates": [{"certification": "6"}]},
                    {"iso_3166_1": "US", "release_dates": [{"certification": ""}, {"certification": "PG"}]}
                ]}
            }),
        );
        assert_eq!((d.rating, d.age_rating.as_deref(), d.age), (Some(7.5), Some("PG"), Some(8)));
        assert_eq!(d.people, [(5, "Ana".into(), "cast"), (6, "Bo".into(), "director")]);
        let none = read(true, &json!({"vote_average": 0.0, "vote_count": 0}));
        assert_eq!(none, Details::default());
    }
}
