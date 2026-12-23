<script lang="ts">
  import type { NumberSummary } from "@reknix/api-client";
  import { page } from "$app/state";
  import BarList from "#lib/components/BarList.svelte";
  import Card from "#lib/components/Card.svelte";
  import ColumnChart from "#lib/components/ColumnChart.svelte";
  import { change } from "#lib/filter.ts";
  import { bucket, day, number } from "#lib/format.ts";

  let { data } = $props();

  const series = [{ name: "events", color: "var(--series-1)" }];
  const count = $derived(data.detail?.daily.reduce((sum, row) => sum + row.count, 0) ?? 0);
  const rows = (counts: { name: string; count: number }[]) => counts.map(({ name, count }) => ({ name, value: count }));
  const columns = (numbers: NumberSummary) =>
    numbers.buckets.map(({ from, count, players }, i) => ({
      label: number(from),
      title: bucket(numbers, i),
      values: [count],
      note: `${number(players)} ${players === 1 ? "player" : "players"}`,
    }));
</script>

<svelte:head><title>Events - reknix</title></svelte:head>

{#if data.types.length === 0}
  <p>No events in the last {data.days} days. A game needs <a href="/keys">a key</a> to send them.</p>
{:else}
  <div class="grid">
    <Card title="Event types" note="Choose one to see what is in it.">
      <BarList
        label="Event types"
        rows={data.types.map(({ event_type, count }) => ({
          name: event_type,
          value: count,
          href: change(page.url, { type: event_type }),
          current: event_type === data.detail?.event_type,
        }))}
      />
    </Card>
    {#if data.detail}
      <Card title="{data.detail.event_type} per day">
        <ColumnChart
          label="{data.detail.event_type} per day"
          by="Day"
          columns={data.detail.daily.map((row) => ({ label: day(row.date), values: [row.count] }))}
          {series}
        />
      </Card>
      {#each data.detail.params as { name, numbers, values, totals } (name)}
        {#if numbers}
          <Card
            title={name}
            note="Median {number(numbers.median)}, average {number(numbers.mean)}, from {number(
              numbers.min,
            )} to {number(numbers.max)}."
          >
            <ColumnChart label={name} by={name} columns={columns(numbers)} {series} />
          </Card>
        {/if}
        {#if values.length > 0}
          <Card title={name} note="How often each value was sent."><BarList label={name} rows={rows(values)} /></Card>
        {/if}
        {#if totals.length > 0}
          <Card title={name} note="Total of each, highest first."><BarList label={name} rows={rows(totals)} /></Card>
        {/if}
      {/each}
    {/if}
  </div>
  {#if data.detail && data.detail.sampled < count}
    <p class="muted">The details come from the newest {number(data.detail.sampled)} of {number(count)} events.</p>
  {/if}
{/if}

<style>
  .grid + p {
    margin-top: 1rem;
    font-size: 0.875rem;
  }
</style>
