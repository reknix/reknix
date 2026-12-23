extends Node
## Reknix analytics client, autoloaded as `Reknix`.
##
## [codeblock]
## Reknix.set_consent(true)  # once, after the player agrees
## Reknix.track("level_end", {"level": 3, "won": true})
## [/codeblock]
##
## Nothing is recorded before consent. Events go out in batches and are kept on
## disk until the server takes them. The player id is random and stays inside
## this game: no device id, name or location is read.

## A batch reached the server.
signal sent(count: int)
## The server refused a batch for good, so it was dropped. Check the settings.
signal refused(status: int, message: String)

const PATH := "user://reknix.json"
## Written first and then renamed, so that a crash cannot damage the saved state.
const TMP := PATH + ".tmp"
## The server allows 8192 bytes of params. The rest is a margin.
const MAX_PARAMS := 8000
## Deeper values become null. The server cannot read very deep JSON.
const MAX_DEPTH := 16
## New events are on disk after this many seconds, so a crash loses little.
const SAVE_DELAY := 5.0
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
## The number of the last event in this session. The server skips numbers it
## has, so an event that is sent twice counts once.
var _seq := 0
var _paused_at := 0.0
var _queue: Array[Dictionary] = []
var _in_flight := 0
var _retry := 0.0
var _platform := {}
var _http := HTTPRequest.new()
var _timer := Timer.new()
var _save_timer := Timer.new()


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
	_save_timer.one_shot = true
	# A game paused with a time scale of 0 still saves (ignored by old versions).
	_save_timer.set("ignore_time_scale", true)
	_save_timer.timeout.connect(_save)
	add_child(_save_timer)
	_platform = {
		"platform": OS.get_name().to_lower().strip_escapes().left(32),
		"app_version": str(ProjectSettings.get_setting("application/config/version", "")).strip_escapes().left(32),
		"os_version": OS.get_version().strip_escapes().left(64),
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
		_save_timer.stop()
		_queue.clear()
		_in_flight = 0
		_player_id = ""
		_session_id = ""
	if not _save() and not agreed:
		# The data must go even when the disk cannot be written.
		DirAccess.remove_absolute(PATH)
		DirAccess.remove_absolute(TMP)


func has_consent() -> bool:
	return _consent


## Records one event. `params` may hold numbers, text, booleans, arrays and
## dictionaries. An empty name, `.` and `..` are ignored.
func track(event_type: String, params := {}) -> void:
	if not _consent or not _add(event_type, params, Time.get_unix_time_from_system()):
		return
	if not is_inside_tree():
		# Another node is still quitting. Timers and requests need the tree.
		_save()
		return
	if _save_timer.is_stopped():
		_save_timer.start(SAVE_DELAY)
	if _queue.size() >= BATCH and _retry == 0.0:
		flush()
	elif _timer.is_stopped() and _in_flight == 0:
		_timer.start(_interval)


## Only queues one event. The server refuses a whole batch for one bad event,
## so everything is made safe here.
func _add(event_type: String, params: Dictionary, at: float) -> bool:
	event_type = _name(event_type)
	if event_type == "":
		return false
	if _queue.size() >= MAX_QUEUE:
		# Events being sent right now sit at the front and must stay there.
		_queue.remove_at(_in_flight)
	var event := {
		"event_type": event_type,
		"params": _fit(params),
		"session_id": _session_id,
		"timestamp": _utc(at),
	}
	if _session_id != "":
		_seq += 1
		event.seq = _seq
	_queue.append(event)
	return true


## Sends waiting events now instead of at the next interval.
func flush() -> void:
	if not _consent or _in_flight > 0 or _queue.is_empty() or _url == "" or _game_id == "":
		return
	if not is_inside_tree():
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
			# Without a pause before it, there was no break.
			if _consent and _paused_at > 0.0 and Time.get_unix_time_from_system() - _paused_at > SESSION_BREAK:
				_end_session(_paused_at)
				_begin_session()
			_paused_at = 0.0
		NOTIFICATION_WM_CLOSE_REQUEST:
			# The game can still cancel this, so the session goes on. It ends when
			# the node leaves the tree.
			if _consent:
				_save()
				flush()
		NOTIFICATION_EXIT_TREE:
			# get_tree().quit() sends no close request. No timers or requests from
			# here: the node is leaving, and its request is cancelled.
			if _consent:
				_end_session(_paused_at if _paused_at > 0.0 else Time.get_unix_time_from_system())
				_in_flight = 0
				_save()


func _begin_session() -> void:
	if _player_id == "":
		_player_id = _random_id()
		_save()
	_session_id = _random_id()
	_seq = 0
	_session_start = Time.get_unix_time_from_system()
	track("session_start")


## Queues `session_end` without sending, so that nothing leaves with a wrong time.
func _end_session(at: float) -> void:
	if _session_id == "":
		return
	_add("session_end", {"seconds": maxi(int(at - _session_start), 0)}, at)
	_session_id = ""


## Writes a second file and renames it over the first, so that one complete file
## always exists. False when the old file was kept.
func _save() -> bool:
	var file := FileAccess.open(TMP, FileAccess.WRITE)
	if not file:
		return false
	var session := {}
	if _session_id != "":
		var end := _paused_at if _paused_at > 0.0 else Time.get_unix_time_from_system()
		session = {"id": _session_id, "start": _session_start, "end": end, "seq": _seq}
	var written := file.store_string(JSON.stringify({
		"consent": _consent, "player_id": _player_id, "platform": _platform,
		"queue": _queue, "session": session,
	}))
	file.flush()
	written = written and file.get_error() == OK
	file.close()
	return written and DirAccess.rename_absolute(TMP, PATH) == OK


func _load() -> void:
	var data: Variant = _read(PATH)
	if data == null:
		data = _read(TMP)
		if data == null:
			return
		# The last run stopped between writing and renaming.
		DirAccess.rename_absolute(TMP, PATH)
	_consent = data.get("consent", false) == true
	_player_id = str(data.get("player_id", ""))
	if not _consent:
		return
	var saved: Variant = data.get("queue", [])
	if saved is Array:
		for event: Variant in saved:
			if not event is Dictionary or _name(str(event.get("event_type", ""))) == "":
				continue
			event.event_type = _name(str(event.event_type))
			# Numbers come back as floats, which are longer, so check the size again.
			var params: Variant = event.get("params")
			event.params = _fit(params if params is Dictionary else {})
			var seq: Variant = event.get("seq")
			if seq is float and seq >= 1.0:
				event.seq = int(seq)
			else:
				event.erase("seq")
			_queue.append(event)
	# The last run was closed by the system: end its session now.
	var session: Variant = data.get("session", {})
	if session is Dictionary and session.has_all(["id", "start", "end"]):
		_session_id = str(session.id)
		_session_start = float(session.start)
		# The last events may have been sent and never stored. A number they had
		# would be skipped, and a gap does no harm.
		_seq = int(session.get("seq", 0)) + MAX_QUEUE
		_end_session(float(session.end))
	# These events happened before a possible update of the game or the system.
	var before: Variant = data.get("platform")
	if before is Dictionary:
		for event in _queue:
			for key: String in _platform:
				if before.get(key) is String and before[key] != _platform[key]:
					event.get_or_add(key, before[key])


## The saved state, or null when the file is missing or damaged.
static func _read(path: String) -> Variant:
	var json := JSON.new()
	if json.parse(FileAccess.get_file_as_string(path)) != OK or not json.data is Dictionary:
		return null
	return json.data


## An event name the server accepts, or "".
static func _name(event_type: String) -> String:
	var clean := event_type.strip_escapes().left(64)
	return "" if clean in [".", ".."] else clean


## A clean copy of the params, without those that would take them over the
## server's size limit.
static func _fit(params: Dictionary) -> Dictionary:
	var kept := {}
	var size := 1
	for key: Variant in params:
		# Every value and character takes a byte or more, so a param that uses up
		# this budget cannot fit. It also stops dictionaries that contain themselves.
		var budget := [MAX_PARAMS]
		var clean_key := _text(str(key))
		var value: Variant = _clean(params[key], 1, budget)
		if budget[0] >= 0:
			var bytes := JSON.stringify({clean_key: value}).to_utf8_buffer().size() - 1
			if size + bytes <= MAX_PARAMS:
				size += bytes
				kept[clean_key] = value
				continue
		push_warning("Reknix: param \"%s\" is too large and was left out." % clean_key.left(64))
	return kept


## A deep copy that JSON.stringify writes as valid JSON.
static func _clean(value: Variant, depth: int, budget: Array) -> Variant:
	budget[0] -= 1
	if budget[0] < 0:
		return null
	match typeof(value):
		TYPE_NIL, TYPE_BOOL, TYPE_INT:
			return value
		TYPE_FLOAT:
			# JSON has no infinity or NaN.
			return value if is_finite(value) else null
		TYPE_DICTIONARY:
			if depth >= MAX_DEPTH:
				return null
			var copy := {}
			for key: Variant in value:
				var clean_key := _text(str(key))
				budget[0] -= clean_key.length()
				if budget[0] < 0:
					break
				copy[clean_key] = _clean(value[key], depth + 1, budget)
			return copy
		TYPE_ARRAY, TYPE_PACKED_INT32_ARRAY, TYPE_PACKED_INT64_ARRAY, TYPE_PACKED_FLOAT32_ARRAY, \
		TYPE_PACKED_FLOAT64_ARRAY, TYPE_PACKED_STRING_ARRAY:
			if depth >= MAX_DEPTH:
				return null
			var items := []
			for item: Variant in value:
				if budget[0] < 0:
					break
				items.append(_clean(item, depth + 1, budget))
			return items
	# JSON.stringify writes every other type as text.
	var text := str(value)
	budget[0] -= text.length()
	return _text(text) if budget[0] >= 0 else null


## Without control characters, except tab and line breaks: JSON.stringify writes
## some of them in a way the server cannot read.
static func _text(text: String) -> String:
	for code in range(1, 32):
		if code != 9 and code != 10 and code != 13:
			text = text.replace(char(code), "")
	return text


static func _utc(unix: float) -> String:
	return Time.get_datetime_string_from_unix_time(int(unix)) + "Z"


static func _random_id() -> String:
	return Crypto.new().generate_random_bytes(16).hex_encode()
