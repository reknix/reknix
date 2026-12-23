<script lang="ts" module>
  export type Column = {
    /** Under the column. */
    label: string;
    /** In the tooltip and the table, when it says more than the label. */
    title?: string;
    /** One value for each series, stacked from the bottom. */
    values: number[];
    note?: string;
  };
  export type Series = { name: string; color: string };
</script>

<script lang="ts">
  import { number, ticks } from "#lib/format.ts";

  type Props = {
    label: string;
    /** Names the first column of the table, such as "Day". */
    by: string;
    columns: Column[];
    series: Series[];
    format?: (value: number) => string;
    /** Write the value on every column. Only for a few columns. */
    showValues?: boolean;
  };
  let { label, by, columns, series, format = number, showValues = false }: Props = $props();

  const total = (column: Column) => column.values.reduce((sum, value) => sum + value, 0);
  const axis = $derived(
    ticks(
      Math.max(...columns.map(total), 0),
      columns.every((column) => column.values.every(Number.isInteger)),
    ),
  );
  const top = $derived(axis[axis.length - 1]);
  const labelEvery = $derived(Math.ceil(columns.length / 6));
  const center = (i: number) => ((i + 0.5) / columns.length) * 100;

  let active = $state<number | null>(null);
  const shown = $derived(active === null ? undefined : columns[active]);
  const describe = (column: Column) =>
    [column.title ?? column.label, ...column.values.map((v, i) => `${series[i].name} ${format(v)}`), column.note ?? ""]
      .filter(Boolean)
      .join(", ");

  function point(event: PointerEvent & { currentTarget: HTMLElement }) {
    const { left, width } = event.currentTarget.getBoundingClientRect();
    const i = Math.floor(((event.clientX - left) / width) * columns.length);
    active = Math.min(Math.max(i, 0), columns.length - 1);
  }

  function press(event: KeyboardEvent) {
    const last = columns.length - 1;
    const now = active ?? last;
    const next = { ArrowLeft: Math.max(now - 1, 0), ArrowRight: Math.min(now + 1, last), Home: 0, End: last }[
      event.key
    ];
    if (next === undefined) return;
    event.preventDefault();
    active = next;
  }
</script>

{#if series.length > 1}
  <ul class="legend">
    {#each series as { name, color } (name)}
      <li><span style:background={color}></span>{name}</li>
    {/each}
  </ul>
{/if}

<div class="chart">
  {#each axis as tick (tick)}
    <div class={["tick", { zero: tick === 0 }]} style:bottom="{(tick / top) * 100}%"><span>{format(tick)}</span></div>
  {/each}

  <!-- One stop for the keyboard: the arrow keys move between columns. -->
  <div
    class="plot"
    role="slider"
    tabindex="0"
    aria-label={label}
    aria-valuemin={0}
    aria-valuemax={columns.length - 1}
    aria-valuenow={active ?? columns.length - 1}
    aria-valuetext={describe(shown ?? columns[columns.length - 1])}
    onpointermove={point}
    onpointerdown={point}
    onpointerleave={() => (active = null)}
    onfocus={() => (active ??= columns.length - 1)}
    onblur={() => (active = null)}
    onkeydown={press}
  >
    {#each columns as column, i (i)}
      <div class={["column", { active: i === active }]}>
        {#each column.values as value, s (s)}
          {#if value > 0}
            <div class="bar" style:height="{(value / top) * 100}%" style:background={series[s].color}></div>
          {/if}
        {/each}
        {#if showValues}<span class="value">{format(total(column))}</span>{/if}
      </div>
    {/each}

    {#each columns as column, i (i)}
      {#if i % labelEvery === Math.floor(labelEvery / 2)}
        <span class="label" style:left="{center(i)}%">{column.label}</span>
      {/if}
    {/each}

    {#if shown && active !== null}
      <div class="tooltip" style:left="clamp(5rem, {center(active)}%, 100% - 5rem)">
        <div class="muted">{shown.title ?? shown.label}</div>
        {#each shown.values as value, s (s)}
          <div><i style:background={series[s].color}></i><b>{format(value)}</b> {series[s].name}</div>
        {/each}
        {#if shown.note}<div class="muted">{shown.note}</div>{/if}
      </div>
    {/if}
  </div>
</div>

<details>
  <summary class="muted">Table</summary>
  <div class="scroll">
    <table>
      <thead>
        <tr>
          <th scope="col">{by}</th>
          {#each series as { name } (name)}<th scope="col">{name}</th>{/each}
          {#if columns.some((column) => column.note)}<th scope="col">Details</th>{/if}
        </tr>
      </thead>
      <tbody>
        {#each columns as column, i (i)}
          <tr>
            <th scope="row">{column.title ?? column.label}</th>
            {#each column.values as value, s (s)}<td>{format(value)}</td>{/each}
            {#if column.note}<td>{column.note}</td>{/if}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
</details>

<style>
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem 1rem;
    padding: 0;
    list-style: none;
    font-size: 0.875rem;
  }

  .legend span {
    display: inline-block;
    width: 10px;
    height: 10px;
    margin-right: 0.4rem;
    border-radius: 2px;
    forced-color-adjust: none;
  }

  /* The margins hold the axis labels. */
  .chart {
    position: relative;
    height: 11rem;
    margin: 1.25rem 0 1.75rem 3rem;
    font-size: 0.75rem;
  }

  .tick {
    position: absolute;
    left: 0;
    right: 0;
    border-top: 1px solid var(--grid);
  }

  .tick.zero {
    border-color: var(--baseline);
  }

  .tick span {
    position: absolute;
    right: 100%;
    padding-right: 0.5rem;
    color: var(--ink-2);
    font-variant-numeric: tabular-nums;
    transform: translateY(-50%);
  }

  .plot {
    position: absolute;
    inset: 0;
    display: flex;
    touch-action: pan-y;
  }

  .column {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column-reverse;
    align-items: center;
    gap: 2px;
    padding: 0 1px;
  }

  .column.active {
    background: color-mix(in srgb, var(--ink) 7%, transparent);
  }

  .bar {
    width: 100%;
    max-width: 24px;
    min-height: 1px;
    flex-shrink: 0;
    forced-color-adjust: none;
  }

  /* Only the end of the whole column is round. */
  .bar:not(:has(~ .bar)) {
    border-radius: 4px 4px 0 0;
  }

  .label {
    position: absolute;
    top: 100%;
    padding-top: 0.35rem;
    color: var(--ink-2);
    white-space: nowrap;
    transform: translateX(-50%);
  }

  .tooltip {
    position: absolute;
    z-index: 1;
    bottom: calc(100% - 2rem);
    width: max-content;
    max-width: 10rem;
    padding: 0.4rem 0.6rem;
    border-radius: 6px;
    background: var(--surface);
    box-shadow:
      0 0 0 1px var(--grid),
      0 4px 12px rgb(0 0 0 / 0.15);
    pointer-events: none;
    transform: translateX(-50%);
  }

  .tooltip i {
    display: inline-block;
    width: 10px;
    height: 3px;
    margin-right: 0.4rem;
    vertical-align: middle;
    forced-color-adjust: none;
  }

  details {
    font-size: 0.875rem;
  }

  summary {
    width: fit-content;
    cursor: pointer;
  }

  .scroll {
    max-height: 16rem;
    overflow: auto;
  }

  th,
  td {
    padding: 0.25rem 0.75rem 0.25rem 0;
    border-bottom: 1px solid var(--grid);
    text-align: left;
    font-variant-numeric: tabular-nums;
  }

  th {
    font-weight: normal;
  }
</style>
