<script lang="ts">
  import { number } from "#lib/format.ts";

  type Row = { name: string; value: number; href?: string; current?: boolean };
  let { label, rows }: { label: string; rows: Row[] } = $props();

  const most = $derived(Math.max(...rows.map((row) => row.value), 0));
</script>

<table aria-label={label}>
  <tbody>
    {#each rows as { name, value, href, current } (name)}
      <tr class={{ current }}>
        <th scope="row">
          {#if href}
            <a {href} aria-current={current ? "true" : undefined}>{name || "(empty)"}</a>
          {:else}
            {name || "(not sent)"}
          {/if}
        </th>
        <td class="track"><div style:width="{most > 0 ? Math.max(0, (value / most) * 100) : 0}%"></div></td>
        <td class="value">{number(value)}</td>
      </tr>
    {/each}
  </tbody>
</table>

<style>
  th,
  td {
    padding: 0.3rem 0;
  }

  th {
    width: 40%;
    padding-right: 0.75rem;
    font-weight: normal;
    text-align: left;
    overflow-wrap: anywhere;
  }

  .current th {
    font-weight: 600;
  }

  a {
    display: block;
  }

  .track div {
    height: 12px;
    min-width: 1px;
    border-radius: 0 4px 4px 0;
    background: var(--series-1);
    forced-color-adjust: none;
  }

  .value {
    width: 1%;
    padding-left: 0.75rem;
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
</style>
