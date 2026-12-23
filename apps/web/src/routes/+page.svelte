<script lang="ts">
  import { page } from "$app/state";
  import BarList from "#lib/components/BarList.svelte";
  import Card from "#lib/components/Card.svelte";
  import ColumnChart from "#lib/components/ColumnChart.svelte";
  import Tile from "#lib/components/Tile.svelte";
  import { day, duration, number, percent } from "#lib/format.ts";

  let { data } = $props();

  const daily = $derived(data.stats?.daily_stats ?? []);
  const total = (field: "new_players" | "sessions" | "seconds") => daily.reduce((sum, row) => sum + row[field], 0);

  // The server sends only the biggest groups.
  const SHARES = 8;
  const cut = (rows: unknown[]) => (rows.length === SHARES ? `Only the ${SHARES} with the most players.` : undefined);
  const retained = $derived(data.stats?.retention_days ?? 0);

  const players = $derived(
    daily.map((row) => ({
      label: day(row.date),
      values: [Math.max(0, row.players - row.new_players), row.new_players],
    })),
  );
  const playTime = $derived(
    daily.map((row) => ({ label: day(row.date), values: [row.players ? row.seconds / 60 / row.players : 0] })),
  );
  const retention = $derived(
    (data.stats?.retention ?? [])
      .filter((row) => row.players > 0)
      .map((row) => ({
        label: `Day ${row.day}`,
        values: [row.returned / row.players],
        note: `${number(row.returned)} of ${number(row.players)} players`,
      })),
  );
</script>

<svelte:head><title>Players - reknix</title></svelte:head>

{#if !data.stats}
  <p>No games yet. <a href="/keys">Add your first game</a> to get a key for it.</p>
{:else if total("sessions") === 0 && data.stats.active_30days === 0}
  <p>
    No play sessions in the last {data.days} days. An event counts here only with a player_id or session_id. See what arrived
    in <a href={"/events" + page.url.search}>Events</a>. A game needs <a href={"/keys" + page.url.search}>a key</a>
    to send events.
  </p>
{:else}
  <dl>
    <Tile label="Active today" value={number(data.stats.active_today)} />
    <Tile label="Active in 7 days" value={number(data.stats.active_7days)} />
    <Tile
      label={retained > 0 && retained < 30 ? `Active in 30 days (only ${retained} kept)` : "Active in 30 days"}
      value={number(data.stats.active_30days)}
    />
    <Tile label="New in {data.days} days" value={number(total("new_players"))} />
    <Tile label="Average session" value={duration(total("seconds") / Math.max(1, total("sessions")))} />
  </dl>

  <div class="grid">
    <Card title="Players per day">
      <ColumnChart
        label="Players per day"
        by="Day"
        columns={players}
        series={[
          { name: "Returning", color: "var(--series-1)" },
          { name: "New", color: "var(--series-2)" },
        ]}
      />
    </Card>
    <Card
      title="Players who come back"
      note="Of the players who started, how many played again exactly that many days later."
    >
      {#if retention.length > 0}
        <ColumnChart
          label="Players who come back"
          by="After"
          columns={retention}
          series={[{ name: "came back", color: "var(--series-1)" }]}
          format={percent}
          showValues
        />
      {:else}
        <p class="muted">Shown two days after the first players start.</p>
      {/if}
    </Card>
    <Card title="Minutes played per player">
      <ColumnChart
        label="Minutes played per player"
        by="Day"
        columns={playTime}
        series={[{ name: "minutes", color: "var(--series-1)" }]}
      />
    </Card>
    <div class="stack">
      <Card title="Players by platform" note={cut(data.stats.platforms)}>
        <BarList
          label="Players by platform"
          rows={data.stats.platforms.map(({ name, players }) => ({ name, value: players }))}
        />
      </Card>
      <Card title="Players by game version" note={cut(data.stats.app_versions)}>
        <BarList
          label="Players by game version"
          rows={data.stats.app_versions.map(({ name, players }) => ({ name, value: players }))}
        />
      </Card>
    </div>
  </div>
  <p class="muted">Days start at midnight UTC.</p>
{/if}

<style>
  dl {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr));
    gap: 1rem;
    margin: 0 0 1rem;
  }

  .stack {
    display: grid;
    gap: 1rem;
    align-content: start;
  }

  .grid + p {
    margin-top: 1rem;
    font-size: 0.875rem;
  }
</style>
