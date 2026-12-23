<script lang="ts">
  import { createClient } from "@sw-analytics/api-client";
  import type { Game, GameStats } from "@sw-analytics/api-client";

  // The Rust server embeds and serves this dashboard itself, so the API
  // is always same-origin - no base URL needed.
  const KEY = "reknix-admin-key";
  let adminKey = $state(sessionStorage.getItem(KEY) ?? "");
  let keyInput = $state("");
  const client = $derived(
    createClient({ baseUrl: "", headers: { Authorization: `Bearer ${adminKey}` } }),
  );

  function signIn(event: SubmitEvent) {
    event.preventDefault();
    sessionStorage.setItem(KEY, keyInput);
    adminKey = keyInput;
    keyInput = "";
  }

  function signOut() {
    sessionStorage.removeItem(KEY);
    adminKey = "";
    games = [];
    stats = null;
    error = null;
  }

  let games = $state<Game[]>([]);
  let selectedGameId = $state<string | null>(null);
  let stats = $state<GameStats | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  async function loadStats(gameId: string) {
    loading = true;
    error = null;
    try {
      const res = await client.getStats({ game_id: gameId });
      if (!res.success) throw new Error(res.error ?? res.message ?? "Request failed");
      stats = res.data as GameStats;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
      stats = null;
    } finally {
      loading = false;
    }
  }

  async function selectGame(gameId: string) {
    selectedGameId = gameId;
    await loadStats(gameId);
  }

  async function loadGames(api: typeof client, select?: string) {
    error = null;
    try {
      const res = await api.listGames();
      if (!res.success) throw new Error(res.error ?? res.message ?? "Request failed");
      games = (res.data as Game[]) ?? [];
      const gameId = select ?? games[0]?.game_id;
      if (gameId) {
        await selectGame(gameId);
      } else {
        loading = false;
      }
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
      loading = false;
    }
  }

  $effect(() => {
    if (adminKey) loadGames(client);
  });

  let newGameId = $state("");
  let keyError = $state<string | null>(null);
  const selectedGame = $derived(games.find((game) => game.game_id === selectedGameId));

  async function changeKeys(gameId: string, change: () => Promise<unknown>) {
    keyError = null;
    try {
      await change();
      await loadGames(client, gameId);
    } catch (e) {
      keyError = e instanceof Error ? e.message : String(e);
    }
  }

  async function addGame(event: SubmitEvent) {
    event.preventDefault();
    const gameId = newGameId;
    await changeKeys(gameId, () => client.createKey(gameId));
    if (!keyError) newGameId = "";
  }

  function deleteKey(gameId: string, key: string) {
    if (confirm(`Delete ${key}? Copies of ${gameId} that use it can no longer send events.`)) {
      changeKeys(gameId, () => client.deleteKey(gameId, key));
    }
  }
</script>

<h1>reknix dashboard</h1>

{#if !adminKey}
  <form onsubmit={signIn}>
    <label>
      Admin key:
      <input type="password" bind:value={keyInput} autocomplete="current-password" required />
    </label>
    <button>Open</button>
  </form>
{:else}
  <button onclick={signOut}>Sign out</button>
{/if}

{#if games.length > 0}
  <label>
    Game:
    <select value={selectedGameId} onchange={(e) => selectGame(e.currentTarget.value)}>
      {#each games as game (game.game_id)}
        <option value={game.game_id}>{game.name || game.game_id}</option>
      {/each}
    </select>
  </label>
{/if}

{#if adminKey && !error}
  <form onsubmit={addGame}>
    <label>
      Add a game:
      <input bind:value={newGameId} placeholder="my-game" pattern="[A-Za-z0-9._\-]+" maxlength="64" required />
    </label>
    <button>Add</button>
  </form>

  {#if selectedGame}
    <h2>Keys for {selectedGame.game_id}</h2>
    <p>Put one in your game. It can only write events for this game.</p>
    <ul>
      {#each selectedGame.keys as key (key)}
        <li><code>{key}</code> <button onclick={() => deleteKey(selectedGame.game_id, key)}>Delete</button></li>
      {:else}
        <li>No key yet.</li>
      {/each}
    </ul>
    <button onclick={() => changeKeys(selectedGame.game_id, () => client.createKey(selectedGame.game_id))}>
      New key
    </button>
  {/if}
  {#if keyError}<p class="error">Error: {keyError}</p>{/if}
{/if}

{#if !adminKey}
  <p>Enter the server's ADMIN_KEY to see your games.</p>
{:else if loading}
  <p>Loading...</p>
{:else if error}
  <p class="error">Error: {error}</p>
{:else if stats}
  <section class="summary">
    <div class="stat">
      <span class="value">{stats.active_today}</span>
      <span class="label">active today</span>
    </div>
    <div class="stat">
      <span class="value">{stats.active_7days}</span>
      <span class="label">active 7d</span>
    </div>
    <div class="stat">
      <span class="value">{stats.active_30days}</span>
      <span class="label">active 30d</span>
    </div>
    <div class="stat">
      <span class="value">{stats.total_players}</span>
      <span class="label">total players</span>
    </div>
    <div class="stat">
      <span class="value">{stats.total_sessions}</span>
      <span class="label">total sessions</span>
    </div>
    <div class="stat">
      <span class="value">{stats.total_events}</span>
      <span class="label">total events</span>
    </div>
  </section>

  <h2>Daily activity</h2>
  <table>
    <thead>
      <tr><th>Date</th><th>Players</th><th>Sessions</th><th>Events</th></tr>
    </thead>
    <tbody>
      {#each stats.daily_stats as day (day.date)}
        <tr>
          <td>{day.date}</td>
          <td>{day.players}</td>
          <td>{day.sessions}</td>
          <td>{day.events}</td>
        </tr>
      {/each}
    </tbody>
  </table>

  <h2>Events by type</h2>
  <table>
    <thead>
      <tr><th>Event type</th><th>Count</th></tr>
    </thead>
    <tbody>
      {#each stats.events_by_type as row (row.event_type)}
        <tr>
          <td>{row.event_type}</td>
          <td>{row.count}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}

<style>
  :global(body) {
    font-family: system-ui, sans-serif;
  }

  .summary {
    display: flex;
    flex-wrap: wrap;
    gap: 1rem;
    margin: 1rem 0;
  }

  .stat {
    display: flex;
    flex-direction: column;
    padding: 0.75rem 1rem;
    border: 1px solid #ccc;
    border-radius: 6px;
    min-width: 8rem;
  }

  .stat .value {
    font-size: 1.5rem;
    font-weight: 700;
  }

  .stat .label {
    font-size: 0.75rem;
    color: #666;
  }

  table {
    border-collapse: collapse;
    margin-bottom: 1.5rem;
  }

  th,
  td {
    border: 1px solid #ccc;
    padding: 0.35rem 0.75rem;
    text-align: left;
  }

  .error {
    color: #b00020;
  }
</style>
