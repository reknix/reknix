<script lang="ts">
  let { label, value }: { label: string; value: string } = $props();
</script>

<div>
  <dt class="muted">{label}</dt>
  <dd>{value}</dd>
</div>

<style>
  div {
    padding: 0.75rem 1rem;
    border-radius: 10px;
    background: var(--surface);
  }

  dt {
    font-size: 0.875rem;
  }

  dd {
    margin: 0;
    font-size: 1.5rem;
    font-weight: 600;
    line-height: 1.3;
  }
</style>
