use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "SW Analytics API",
        version = "0.1.0",
        description = "High-throughput analytics event ingestion and stats API"
    ),
    paths(
        sw_analytics_rs::handler::health,
        sw_analytics_rs::handler::list_games,
        sw_analytics_rs::handler::get_stats,
        sw_analytics_rs::handler::latest_events,
        sw_analytics_rs::handler::ingest_events,
    ),
    components(schemas(
        sw_analytics_rs::model::Event,
        sw_analytics_rs::model::EventBatch,
        sw_analytics_rs::model::Game,
        sw_analytics_rs::model::GameStats,
        sw_analytics_rs::model::EventTypeCount,
        sw_analytics_rs::model::DailyStat,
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
