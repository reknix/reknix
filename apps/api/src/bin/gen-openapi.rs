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
        title = "SW Analytics API",
        version = "0.1.0",
        description = "High-throughput analytics event ingestion and stats API"
    ),
    paths(
        sw_analytics_rs::handler::health,
        sw_analytics_rs::handler::games::list_games,
        sw_analytics_rs::handler::games::create_key,
        sw_analytics_rs::handler::games::delete_key,
        sw_analytics_rs::handler::stats::get_stats,
        sw_analytics_rs::handler::stats::latest_events,
        sw_analytics_rs::handler::stats::event_types,
        sw_analytics_rs::handler::stats::event_detail,
        sw_analytics_rs::handler::ingest::ingest_events,
    ),
    components(schemas(
        sw_analytics_rs::model::Event,
        sw_analytics_rs::model::EventBatch,
        sw_analytics_rs::model::Game,
        sw_analytics_rs::model::GameStats,
        sw_analytics_rs::model::EventTypeCount,
        sw_analytics_rs::model::EventDetail,
        sw_analytics_rs::model::Response,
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
