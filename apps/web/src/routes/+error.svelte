<script lang="ts">
  import { invalidateAll } from "$app/navigation";
  import { page } from "$app/state";
</script>

<p class="error" role="alert">{page.error?.message}</p>
<button onclick={() => invalidateAll()}>Try again</button>
