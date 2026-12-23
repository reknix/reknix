extends Node
## Reknix analytics client, autoloaded as `Reknix`.
##
## [codeblock]
## Reknix.set_consent(true)  # once, after the player agrees
## Reknix.track("level_end", {"level": 3, "won": true})
## [/codeblock]
##
## Nothing is recorded before consent. Events wait in memory, go out in batches,
## and are kept on disk while the player is offline. The player id is random and
## stays inside this game: no device id, name or location is read.

## A batch reached the server.
signal sent(count: int)
## The server refused a batch for good, so it was dropped. Check the settings.
signal refused(status: int, message: String)

const PATH := "user://reknix.json"
## The server accepts at most 100 events in one request.
const BATCH := 50
## Oldest events are dropped above this, so a long offline time stays small.
const MAX_QUEUE := 1000
const RETRY_MIN := 5.0
const RETRY_MAX := 600.0
## A shorter break, such as a full-screen ad, stays in the same session.
const SESSION_BREAK := 300.0

var _url := ""
var _game_id := ""
var _headers := PackedStringArray()
var _interval := 30.0

var _consent := false
var _player_id := ""
var _session_id := ""
var _session_start := 0.0
var _paused_at := 0.0
var _queue: Array[Dictionary] = []
var _in_flight := 0
var _retry := 0.0
var _platform := {}
var _http := HTTPRequest.new()
var _timer := Timer.new()


func _ready() -> void:
	process_mode = Node.PROCESS_MODE_ALWAYS
	configure(
		ProjectSettings.get_setting("reknix/server_url", ""),
		ProjectSettings.get_setting("reknix/game_id", ""),
		ProjectSettings.get_setting("reknix/game_key", ""),
		ProjectSettings.get_setting("reknix/send_every_seconds", 30.0),
	)
	_http.timeout = 15.0
	_http.use_threads = OS.has_feature("threads")
	_http.request_completed.connect(_on_response)
	add_child(_http)
	_timer.one_shot = true
	_timer.timeout.connect(flush)
	add_child(_timer)
	_platform = {
		"platform": OS.get_name().to_lower().left(32),
		"app_version": str(ProjectSettings.get_setting("application/config/version", "")).left(32),
		"os_version": OS.get_version().left(64),
	}
	_load()
	if _consent:
		_begin_session()


## Sets the server by code instead of Project Settings.
func configure(url: String, game_id: String, game_key := "", send_every := 30.0) -> void:
	_url = url.strip_edges().trim_suffix("/")
	_game_id = game_id.left(64)
	_interval = maxf(send_every, 1.0)
	_headers = PackedStringArray(["Content-Type: application/json"])
	if game_key != "":
		_headers.append("X-Game-Key: " + game_key)


## Stores the player's choice. Refusing deletes the player id and every event
## that was not sent yet.
func set_consent(agreed: bool) -> void:
	if agreed == _consent:
		return
	_consent = agreed
	if agreed:
		_begin_session()
	else:
		_http.cancel_request()
		_timer.stop()
		_queue.clear()
		_in_flight = 0
		_player_id = ""
		_session_id = ""
	_save()


func has_consent() -> bool:
	return _consent


## Records one event. `params` may hold numbers, text, booleans, arrays and
## dictionaries.
func track(event_type: String, params := {}) -> void:
	if not _consent or event_type == "":
		return
	if _queue.size() >= MAX_QUEUE:
		# Events being sent right now sit at the front and must stay there.
		_queue.remove_at(_in_flight)
	_queue.append({
		"event_type": event_type.left(64),
		"params": params.duplicate(true),
		"session_id": _session_id,
		"timestamp": _utc(Time.get_unix_time_from_system()),
	})
	if _queue.size() >= BATCH and _retry == 0.0:
		flush()
	elif _timer.is_stopped() and _in_flight == 0:
		_timer.start(_interval)


## Sends waiting events now instead of at the next interval.
func flush() -> void:
	if not _consent or _in_flight > 0 or _queue.is_empty() or _url == "" or _game_id == "":
		return
	var count := mini(_queue.size(), BATCH)
	var body := {"game_id": _game_id, "player_id": _player_id, "events": _queue.slice(0, count)}
	body.merge(_platform)
	_timer.stop()
	_in_flight = count
	if _http.request(_url + "/api/v1/events", _headers, HTTPClient.METHOD_POST, JSON.stringify(body)) != OK:
		_in_flight = 0
		_wait_and_retry()


func pending() -> int:
	return _queue.size()


func _on_response(result: int, status: int, _h: PackedStringArray, body: PackedByteArray) -> void:
	var count := _in_flight
	_in_flight = 0
	if count == 0:
		return
	if result == HTTPRequest.RESULT_SUCCESS and status == 200:
		_drop(count)
		_retry = 0.0
		sent.emit(count)
	elif result == HTTPRequest.RESULT_SUCCESS and status in [400, 413, 422]:
		# These events can never be accepted. Sending them again would block
		# every later event.
		_drop(count)
		var message := body.get_string_from_utf8().left(200)
		push_warning("Reknix: %d events refused (%d): %s" % [count, status, message])
		refused.emit(status, message)
	else:
		if status in [401, 403]:
			push_warning("Reknix: the server refused the game key. Check reknix/game_key.")
		_wait_and_retry()
		return
	if _queue.size() >= BATCH:
		flush()
	elif not _queue.is_empty():
		_timer.start(_interval)


func _drop(count: int) -> void:
	_queue = _queue.slice(count)
	_save()


## Waits longer after each failure, with a random part so that all players do
## not come back at the same second after an outage.
func _wait_and_retry() -> void:
	_retry = clampf(_retry * 2.0, RETRY_MIN, RETRY_MAX)
	_timer.start(_retry * randf_range(0.75, 1.25))
	_save()


func _notification(what: int) -> void:
	match what:
		NOTIFICATION_APPLICATION_PAUSED:
			# The system may close a paused app without another word, so
			# everything goes to disk now.
			_paused_at = Time.get_unix_time_from_system()
			if _consent:
				_save()
				flush()
		NOTIFICATION_APPLICATION_RESUMED:
			if _consent and Time.get_unix_time_from_system() - _paused_at > SESSION_BREAK:
				_end_session(_paused_at)
				_begin_session()
			_paused_at = 0.0
		NOTIFICATION_WM_CLOSE_REQUEST:
			if _consent:
				_end_session(Time.get_unix_time_from_system())
				_save()
				flush()


func _begin_session() -> void:
	if _player_id == "":
		_player_id = _random_id()
		_save()
	_session_id = _random_id()
	_session_start = Time.get_unix_time_from_system()
	track("session_start")


func _end_session(at: float) -> void:
	if _session_id == "":
		return
	track("session_end", {"seconds": maxi(int(at - _session_start), 0)})
	_queue.back().timestamp = _utc(at)
	_session_id = ""

func _save() -> void:
	var file := FileAccess.open(PATH, FileAccess.WRITE)
	if file:
		var session := {}
		if _session_id != "":
			var end := _paused_at if _paused_at > 0.0 else Time.get_unix_time_from_system()
			session = {"id": _session_id, "start": _session_start, "end": end}
		file.store_string(JSON.stringify({
			"consent": _consent, "player_id": _player_id, "queue": _queue, "session": session,
		}))


func _load() -> void:
	if not FileAccess.file_exists(PATH):
		return
	var data: Variant = JSON.parse_string(FileAccess.get_file_as_string(PATH))
	if not data is Dictionary:
		return
	_consent = data.get("consent", false) == true
	_player_id = str(data.get("player_id", ""))
	var saved: Variant = data.get("queue", [])
	if _consent and saved is Array:
		for event: Variant in saved:
			if event is Dictionary:
				_queue.append(event)
	# The last run was closed by the system: end its session now.
	var session: Variant = data.get("session", {})
	if _consent and session is Dictionary and session.has_all(["id", "start", "end"]):
		_session_id = str(session.id)
		_session_start = float(session.start)
		_end_session(float(session.end))


static func _utc(unix: float) -> String:
	return Time.get_datetime_string_from_unix_time(int(unix)) + "Z"


static func _random_id() -> String:
	return Crypto.new().generate_random_bytes(16).hex_encode()
