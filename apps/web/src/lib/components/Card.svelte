<script lang="ts">
  import type { Snippet } from "svelte";

  let { title, note, children }: { title: string; note?: string; children: Snippet } = $props();
</script>

<section>
  <h2>{title}</h2>
  {#if note}<p class="muted">{note}</p>{/if}
  {@render children()}
</section>

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    min-width: 0;
    padding: 1rem;
    border-radius: 10px;
    background: var(--surface);
  }

  p {
    font-size: 0.875rem;
  }
</style>
