use utoipa::openapi::RefOr;
use utoipa::openapi::schema::{AllOfBuilder, ObjectBuilder, Ref};
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

/// The handlers name what is in `data`. This puts the envelope around it.
struct Enveloped;

impl Modify for Enveloped {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let paths = openapi.paths.paths.values_mut();
        let operations = paths.flat_map(|path| [&mut path.get, &mut path.post, &mut path.delete]);
        for operation in operations.flatten() {
            let success = operation.responses.responses.iter_mut();
            for (_, response) in success.filter(|(status, _)| status.starts_with('2')) {
                let RefOr::T(response) = response else {
                    continue;
                };
                for content in response.content.values_mut() {
                    let RefOr::T(content) = content else {
                        continue;
                    };
                    let Some(data) = content.schema.take() else {
                        continue;
                    };
                    let data = ObjectBuilder::new().property("data", data).required("data");
                    let envelope = AllOfBuilder::new()
                        .item(Ref::from_schema_name("Response"))
                        .item(data);
                    content.schema = Some(envelope.into());
                }
            }
        }
    }
}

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
    modifiers(&Keys, &Enveloped),
    info(
        title = "reknix API",
        version = env!("CARGO_PKG_VERSION"),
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
