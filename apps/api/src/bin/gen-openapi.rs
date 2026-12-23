use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

struct Keys;

impl Modify for Keys {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_default();
        let game = SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::new("X-Game-Key")));
        let admin = SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build());
        components.add_security_scheme("x_game_key", game);
        components.add_security_scheme("admin_key", admin);
    }
}

#[derive(OpenApi)]
#[openapi(
    modifiers(&Keys),
    info(
        title = "reknix API",
        version = "0.1.0",
        description = "High-throughput analytics event ingestion and stats API"
    ),
    paths(
        reknix::handler::health,
        reknix::handler::games::list_games,
        reknix::handler::games::create_key,
        reknix::handler::games::delete_key,
        reknix::handler::stats::get_stats,
        reknix::handler::stats::latest_events,
        reknix::handler::stats::event_types,
        reknix::handler::stats::event_detail,
        reknix::handler::ingest::ingest_events,
    ),
    components(schemas(
        reknix::model::Event,
        reknix::model::EventBatch,
        reknix::model::Game,
        reknix::model::GameStats,
        reknix::model::EventTypeCount,
        reknix::model::EventDetail,
        reknix::model::Response,
    )),
    tags(
        (name = "health", description = "Health check endpoints"),
        (name = "games", description = "Game registry endpoints"),
        (name = "stats", description = "Statistics endpoints"),
        (name = "events", description = "Event ingestion and query endpoints"),
    )
)]
struct ApiDoc;

fn main() {
    println!("{}", ApiDoc::openapi().to_pretty_json().unwrap());
}
