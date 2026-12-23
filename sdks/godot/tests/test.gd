extends Node
## Headless SDK test: godot --headless --path sdks/godot res://tests/test.tscn
## A small server in this script answers the SDK. With REKNIX_E2E_URL and
## REKNIX_E2E_KEY set, it also sends events to a real server.

const Client := preload("res://addons/reknix/reknix.gd")
const PORT := 18473

var _server := TCPServer.new()
var _peer: StreamPeerTCP
var _data := PackedByteArray()
var _requests: Array[Dictionary] = []
var _replies: Array[int] = []
var _failed := 0


func _ready() -> void:
	_fresh()
	_check(_server.listen(PORT, "127.0.0.1") == OK, "test server listens")
	await _without_consent_nothing_is_recorded()
	await _batches_arrive()
	await _failures_are_retried_and_survive_a_restart()
	await _events_are_numbered()
	await _refused_events_do_not_block()
	_queue_is_bounded()
	_breaks_and_sessions()
	await _refusing_consent_deletes_data()
	_leaving_the_tree_ends_the_session()
	await _a_killed_game_keeps_its_events()
	await _a_cancelled_quit_keeps_the_session()
	await _a_bad_event_costs_no_other()
	_a_damaged_state_file_is_survived()
	await _a_long_break_with_a_full_batch()
	await _restored_events_keep_their_version()
	if OS.has_environment("REKNIX_E2E_URL"):
		await _real_server()
	print("SDK tests: ", "FAILED %d" % _failed if _failed else "all passed")
	get_tree().quit(1 if _failed else 0)


func _process(_d: float) -> void:
	if _peer == null and _server.is_connection_available():
		_peer = _server.take_connection()
		_data.clear()
	if _peer == null:
		return
	_peer.poll()
	if _peer.get_status() != StreamPeerTCP.STATUS_CONNECTED:
		# A freed client cancelled its request.
		_peer = null
		return
	if _peer.get_available_bytes() > 0:
		_data.append_array(_peer.get_data(_peer.get_available_bytes())[1])
	var text := _data.get_string_from_utf8()
	var split := text.find("\r\n\r\n")
	if split < 0:
		return
	var head := text.left(split)
	var length := 0
	for line in head.split("\r\n"):
		if line.to_lower().begins_with("content-length:"):
			length = line.get_slice(":", 1).to_int()
	if _data.size() < split + 4 + length:
		return
	var raw := _data.slice(split + 4, split + 4 + length)
	_requests.append({"head": head, "raw": raw, "body": JSON.parse_string(raw.get_string_from_utf8())})
	var status: int = _replies.pop_front() if _replies else 200
	_peer.put_data(("HTTP/1.1 %d X\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}" % status).to_utf8_buffer())
	_peer.disconnect_from_host()
	_peer = null


func _client() -> Client:
	var c := Client.new()
	add_child(c)
	c.configure("http://127.0.0.1:%d/" % PORT, "test-game", "key-1")
	return c


func _check(ok: bool, what: String) -> void:
	print("  ok    " if ok else "  FAIL  ", what)
	if not ok:
		_failed += 1


func _fresh() -> void:
	DirAccess.remove_absolute(Client.PATH)
	DirAccess.remove_absolute(Client.TMP)
	_requests.clear()


func _stored() -> String:
	return FileAccess.get_file_as_string(Client.PATH)


func _write(path: String, text: String) -> void:
	var file := FileAccess.open(path, FileAccess.WRITE)
	file.store_string(text)
	file.close()


func _names(events: Array) -> Array:
	return events.map(func(e: Dictionary) -> String: return e.event_type)


func _until(done: Callable, seconds := 5.0) -> bool:
	var end := Time.get_ticks_msec() + int(seconds * 1000)
	while not done.call() and Time.get_ticks_msec() < end:
		await get_tree().process_frame
	return done.call()


func _without_consent_nothing_is_recorded() -> void:
	var c := _client()
	c.track("a")
	c.flush()
	await get_tree().create_timer(0.2).timeout
	_check(c.pending() == 0 and _requests.is_empty(), "nothing is recorded without consent")
	_check(not FileAccess.file_exists(Client.PATH), "nothing is stored without consent")
	c.free()


func _batches_arrive() -> void:
	var c := _client()
	c.set_consent(true)
	c.track("level_end", {"level": 3, "won": true})
	c.flush()
	_check(await _until(func() -> bool: return c.pending() == 0), "a batch is sent")
	var r := _requests[0]
	var body: Dictionary = r.body
	_check("POST /api/v1/events " in r.head, "it goes to the events endpoint")
	_check("X-Game-Key: key-1" in r.head, "with the game key")
	_check(body.game_id == "test-game" and body.player_id.length() == 32, "with game and player ids")
	_check(body.events.map(func(e: Dictionary) -> String: return e.event_type)
			== ["session_start", "level_end"], "in order, with the session start")
	_check(body.events[1].params.level == 3 and body.events[1].timestamp.ends_with("Z"), "with params and UTC time")
	_check(body.events[1].session_id == body.events[0].session_id, "in one session")
	for i in Client.BATCH:
		c.track("many")
	_check(await _until(func() -> bool: return c.pending() == 0), "a full batch goes out by itself")
	c.free()


func _failures_are_retried_and_survive_a_restart() -> void:
	_requests.clear()
	_replies.assign([500])
	var c := _client()
	c.track("kept")
	var count := c.pending()
	c.flush()
	await _until(func() -> bool: return _requests.size() == 1 and c._in_flight == 0)
	_check(c.pending() == count, "events stay after a server error")
	_check(not c._timer.is_stopped() and c._timer.wait_time >= 3.0, "the retry waits")
	var player: String = c._player_id
	c.free()
	var again := _client()
	_check(again._player_id == player, "the player id survives a restart")
	_check(again.pending() == count + 2, "unsent events survive a restart")
	_check(again._queue[count].event_type == "session_end"
			and again._queue[count].session_id == again._queue[count - 1].session_id, "a killed session is ended")
	again.flush()
	_check(await _until(func() -> bool: return again.pending() == 0), "and are sent later")
	again.free()


func _events_are_numbered() -> void:
	_fresh()
	_replies.assign([500])
	var c := _client()
	c.set_consent(true)
	c.track("kept")
	c.flush()
	await _until(func() -> bool: return _requests.size() == 1 and c._in_flight == 0)
	var at_the_crash := _stored()
	c.free()
	_write(Client.PATH, at_the_crash)
	var again := _client()
	again.flush()
	_check(await _until(func() -> bool: return again.pending() == 0), "a batch is sent again after a crash")
	var sent: Array = _requests[0].body.events
	var events: Array = _requests[1].body.events
	_check(events.slice(0, 2) == sent and sent[0].seq == 1 and sent[1].seq == 2, "with the same numbers")
	_check(events[2].event_type == "session_end" and events[2].seq > Client.MAX_QUEUE and events[3].seq == 1,
			"and a new session starts at 1")
	_check(not ".0," in _requests[1].raw.get_string_from_utf8().replace("\"seconds\":", ""), "as whole numbers")
	again.free()


func _refused_events_do_not_block() -> void:
	_replies.assign([400])
	var c := _client()
	var seen := []
	c.refused.connect(func(status: int, _m: String) -> void: seen.append(status))
	c.flush()
	_check(await _until(func() -> bool: return c.pending() == 0) and seen == [400], "refused events are dropped and reported")
	c.free()


func _queue_is_bounded() -> void:
	var c := _client()
	c.configure("", "")
	for i in Client.MAX_QUEUE + 20:
		c.track("n", {"i": i})
	_check(c.pending() == Client.MAX_QUEUE, "the queue has a limit")
	_check(c._queue.back().params.i == Client.MAX_QUEUE + 19, "and keeps the newest events")
	c.free()


func _breaks_and_sessions() -> void:
	var c := _client()
	c.configure("", "")
	var session: String = c._session_id
	c._notification(NOTIFICATION_APPLICATION_PAUSED)
	c._notification(NOTIFICATION_APPLICATION_RESUMED)
	_check(c._session_id == session, "a short break, such as an ad, keeps the session")
	c._notification(NOTIFICATION_APPLICATION_PAUSED)
	c._paused_at -= Client.SESSION_BREAK + 1
	c._notification(NOTIFICATION_APPLICATION_RESUMED)
	_check(c._session_id != session, "a long break starts a new session")
	_check(c._queue[-2].event_type == "session_end" and c._queue[-2].session_id == session, "and ends the old one")
	c.free()


func _refusing_consent_deletes_data() -> void:
	var c := _client()
	c.track("secret")
	c.set_consent(false)
	var stored := FileAccess.get_file_as_string(Client.PATH)
	_check(c.pending() == 0 and c._player_id == "" and not "secret" in stored, "refusing deletes the data")
	c.free()


func _leaving_the_tree_ends_the_session() -> void:
	_fresh()
	var c := _client()
	c.set_consent(true)
	c.track("before_quit")
	var session: String = c._session_id
	# What get_tree().quit() does: no close request.
	c.free()
	var state: Dictionary = JSON.parse_string(_stored())
	_check(_names(state.queue) == ["session_start", "before_quit", "session_end"]
			and state.queue[2].session_id == session and state.session.is_empty(),
			"a quit without a close request keeps events and ends the session")


func _a_killed_game_keeps_its_events() -> void:
	_fresh()
	var c := _client()
	c.set_consent(true)
	c.track("before_crash")
	_check(await _until(func() -> bool: return "before_crash" in _stored(), 7.0), "new events reach disk by themselves")
	var at_the_crash := _stored()
	c.free()
	# Nothing ran at exit.
	_write(Client.PATH, at_the_crash)
	var again := _client()
	_check(_names(again._queue) == ["session_start", "before_crash", "session_end", "session_start"],
			"a killed game keeps them and its session is ended")
	again.free()


func _a_cancelled_quit_keeps_the_session() -> void:
	_fresh()
	var c := _client()
	c.set_consent(true)
	var session: String = c._session_id
	c._notification(NOTIFICATION_APPLICATION_RESUMED)
	_check(c._session_id == session, "a resume without a pause keeps the session")
	c._notification(NOTIFICATION_WM_CLOSE_REQUEST)
	c.track("still_playing")
	_check(c._session_id == session and _names(c._queue) == ["session_start", "still_playing"]
			and c._queue[1].session_id == session, "a cancelled quit keeps the session")
	_check("session_start" in _stored(), "and saves at the close request")
	_check(await _until(func() -> bool: return _requests.size() == 1 and c._in_flight == 0), "and sends")
	c.free()


func _a_bad_event_costs_no_other() -> void:
	_fresh()
	var c := _client()
	c.set_consent(true)
	var loop := {}
	loop.a = loop
	loop.b = loop
	var deep: Variant = 1
	for i in 200:
		deep = [deep]
	c.track("odd", {
		"inf": INF, "nan": NAN, "text": "a" + char(11) + char(1) + "b\tc", "k" + char(2): 1,
		"floats": PackedFloat32Array([INF, 1.5]), "nested": {"v": [-INF, Vector2(INF, 0)]},
		"deep": deep, "loop": loop,
	})
	loop.clear()
	for bad: String in ["", ".", "..", char(1) + "."]:
		c.track(bad)
	c.track("na" + char(11) + "me")
	c.track("big", {"huge": "Ñ".repeat(5000), "half": "x".repeat(5000), "other": "y".repeat(5000), "small": 1})
	c.track("after")
	c.flush()
	_check(await _until(func() -> bool: return c.pending() == 0), "a batch with odd values is sent")
	var raw: PackedByteArray = _requests[0].raw
	var text := raw.get_string_from_utf8()
	var control := false
	for byte in raw:
		control = control or byte < 32
	_check(not control and not "1e99999" in text and not "\\v" in text, "as JSON the server can read")
	var events: Array = _requests[0].body.events
	_check(_names(events) == ["session_start", "odd", "name", "big", "after"], "without the names it refuses")
	var odd: Dictionary = events[1].params
	_check(odd.inf == null and odd.nan == null and odd.text == "ab\tc" and odd.k == 1
			and odd.floats == [null, 1.5] and odd.nested.v[0] == null, "with bad values cleaned")
	_check(events[3].params.keys() == ["half", "small"], "and params that do not fit left out")
	c.free()


func _a_damaged_state_file_is_survived() -> void:
	_fresh()
	_write(Client.PATH, "{\"consent\": tr")
	var c := _client()
	_check(not c.has_consent() and c.pending() == 0, "a damaged state file is ignored")
	c.set_consent(true)
	var good := _stored()
	_check("session_start" in good and not FileAccess.file_exists(Client.TMP), "and replaced")
	# A directory in the way makes the next write fail.
	DirAccess.make_dir_absolute(Client.TMP)
	_check(not c._save() and _stored() == good, "a failed write keeps the old file")
	DirAccess.remove_absolute(Client.TMP)
	c.free()
	for damaged: bool in [true, false]:
		_fresh()
		if damaged:
			_write(Client.PATH, "{")
		_write(Client.TMP, good)
		var again := _client()
		_check(again.has_consent() and again._queue[0].event_type == "session_start"
				and FileAccess.file_exists(Client.PATH), "the second file is used when the first is lost")
		again.free()


func _a_long_break_with_a_full_batch() -> void:
	_fresh()
	var c := _client()
	c.configure("", "")
	c.set_consent(true)
	for i in Client.BATCH - 2:
		c.track("n")
	c._notification(NOTIFICATION_APPLICATION_PAUSED)
	c._paused_at -= Client.SESSION_BREAK + 1
	var at: float = c._paused_at
	c.configure("http://127.0.0.1:%d/" % PORT, "test-game")
	c._notification(NOTIFICATION_APPLICATION_RESUMED)
	_check(await _until(func() -> bool: return _requests.size() == 1 and c._in_flight == 0), "a batch goes out")
	var last: Dictionary = _requests[0].body.events.back()
	_check(last.event_type == "session_end" and last.timestamp == Client._utc(at),
			"session_end leaves with the time of the pause")
	c.free()


func _restored_events_keep_their_version() -> void:
	_fresh()
	_write(Client.PATH, JSON.stringify({
		"consent": true, "player_id": "p",
		"platform": {"platform": "old-system", "app_version": "0.9", "os_version": "1"},
		"queue": [{"event_type": "old", "session_id": "s", "timestamp": "2026-01-01T00:00:00Z"}],
		"session": {"id": "s", "start": 1767225600, "end": 1767225610},
	}))
	var c := _client()
	c.flush()
	_check(await _until(func() -> bool: return c.pending() == 0), "restored events are sent")
	var events: Array = _requests[0].body.events
	_check(_names(events) == ["old", "session_end", "session_start"]
			and events[0].app_version == "0.9" and events[1].app_version == "0.9"
			and events[1].platform == "old-system", "with the version they happened on")
	_check(not events[2].has("app_version") and _requests[0].body.app_version == c._platform.app_version,
			"and new events with the current one")
	c.free()


func _real_server() -> void:
	# Exactly session_start and level_end: CI counts them.
	_fresh()
	var c := _client()
	c.configure(OS.get_environment("REKNIX_E2E_URL"), "sdk-e2e", OS.get_environment("REKNIX_E2E_KEY"))
	c.set_consent(true)
	c.track("level_end", {"level": 1, "name": "Ñanay 🩴"})
	c.flush()
	_check(await _until(func() -> bool: return c.pending() == 0, 15.0) and c._retry == 0.0, "a real server accepts the events")
	c.free()
