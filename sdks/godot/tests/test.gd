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
	DirAccess.remove_absolute(Client.PATH)
	_check(_server.listen(PORT, "127.0.0.1") == OK, "test server listens")
	await _without_consent_nothing_is_recorded()
	await _batches_arrive()
	await _failures_are_retried_and_survive_a_restart()
	await _refused_events_do_not_block()
	_queue_is_bounded()
	_breaks_and_sessions()
	await _refusing_consent_deletes_data()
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
	_requests.append({"head": head, "body": JSON.parse_string(text.substr(split + 4))})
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


func _real_server() -> void:
	var c := _client()
	c.configure(OS.get_environment("REKNIX_E2E_URL"), "sdk-e2e", OS.get_environment("REKNIX_E2E_KEY"))
	c.set_consent(true)
	c.track("level_end", {"level": 1, "name": "Ñanay 🩴"})
	c.flush()
	_check(await _until(func() -> bool: return c.pending() == 0, 15.0) and c._retry == 0.0, "a real server accepts the events")
	c.free()
