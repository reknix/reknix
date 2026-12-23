<script lang="ts">
  import { ApiError } from "@reknix/api-client";
  import { invalidateAll } from "$app/navigation";
  import Card from "#lib/components/Card.svelte";
  import { api } from "#lib/session.ts";

  let { data } = $props();
  let newGame = $state("");
  let problem = $state("");
  let copied = $state("");
  // One action at a time: a double click must not make two keys.
  let busy = $state(false);

  async function run(action: () => Promise<unknown>) {
    if (busy) return false;
    busy = true;
    problem = "";
    try {
      await action();
      await invalidateAll();
      return true;
    } catch (error) {
      // Loading again notices the refused key and shows the sign-in form.
      if (error instanceof ApiError && error.status === 401) await invalidateAll();
      else problem = error instanceof Error ? error.message : String(error);
      return false;
    } finally {
      busy = false;
    }
  }

  async function add(event: SubmitEvent) {
    event.preventDefault();
    if (await run(() => api().createKey(newGame))) newGame = "";
  }

  function remove(game: string, key: string) {
    if (confirm(`Delete ${key}? Copies of ${game} that use it can no longer send events.`)) {
      run(() => api().deleteKey(game, key));
    }
  }

  async function copy(key: string) {
    // Browsers only allow this over https or on localhost.
    problem = "";
    try {
      await navigator.clipboard.writeText(key);
      copied = key;
    } catch {
      problem = "Could not copy. Select the key and copy it by hand.";
    }
  }
</script>

<svelte:head><title>Games and keys - reknix</title></svelte:head>

<form onsubmit={add}>
  <label for="game">Add a game</label>
  <input id="game" bind:value={newGame} placeholder="my-game" pattern="[A-Za-z0-9._\-]+" maxlength="64" required />
  <button disabled={busy}>Add</button>
</form>
{#if problem}<p class="error" role="alert">{problem}</p>{/if}
<p class="muted">A key goes into your game. It can only write events for that game, so it is not a secret.</p>

<div class="grid">
  {#each data.games ?? [] as game (game.game_id)}
    <Card title={game.name || game.game_id}>
      <ul>
        {#each game.keys as key (key)}
          <li>
            <code>{key}</code>
            {#if isSecureContext}<button onclick={() => copy(key)}>{copied === key ? "Copied" : "Copy"}</button>{/if}
            <button disabled={busy} onclick={() => remove(game.game_id, key)}>Delete</button>
          </li>
        {:else}
          <li class="muted">No key yet.</li>
        {/each}
      </ul>
      <button class="new" disabled={busy} onclick={() => run(() => api().createKey(game.game_id))}>New key</button>
    </Card>
  {/each}
</div>

<style>
  form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }

  form + p,
  p + p,
  .grid {
    margin-top: 0.75rem;
  }

  ul {
    padding: 0;
    list-style: none;
  }

  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding: 0.25rem 0;
  }

  code {
    flex: 1 1 14rem;
    overflow-wrap: anywhere;
  }

  .new {
    align-self: flex-start;
  }
</style>
