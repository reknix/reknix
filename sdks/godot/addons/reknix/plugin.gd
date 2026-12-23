@tool
extends EditorPlugin
## Adds the `Reknix` autoload and its page in Project Settings.

const SETTINGS := {
	"reknix/server_url": "",
	"reknix/game_id": "",
	"reknix/game_key": "",
	"reknix/send_every_seconds": 30.0,
}


func _enable_plugin() -> void:
	add_autoload_singleton("Reknix", "res://addons/reknix/reknix.gd")


func _disable_plugin() -> void:
	remove_autoload_singleton("Reknix")


func _enter_tree() -> void:
	for key: String in SETTINGS:
		if not ProjectSettings.has_setting(key):
			ProjectSettings.set_setting(key, SETTINGS[key])
		ProjectSettings.set_initial_value(key, SETTINGS[key])
		ProjectSettings.set_as_basic(key, true)
