# Snapmaker U1 Read-Only Moonraker Wire Schema

Clean-room reference of public HTTP GET JSON objects observed directly from a live Snapmaker U1 (`Moonraker :7125` and HTTP `:80`). No firmware source code is copied or referenced; this document records wire shapes only so every agent and test uses exact field names.

## Verified Moonraker Objects (`GET /printer/objects/query`)

Core U1 hardware sensor and spool objects (see [Every Field the Cockpit Reads](#every-field-the-cockpit-reads) below for the complete per-field polling inventory including `bed_mesh`, `tmc2240 stepper_x`/`stepper_y`, `homing_precise_corexy`, `toolhead`, `print_stats`, `virtual_sdcard`, `heater_bed`, `configfile`, and `gcode_move`):

| Object | Verified Fields | Notes |
|---|---|---|
| `extruder`, `extruder1`, `extruder2`, `extruder3` | `temperature`, `target`, `nozzle_diameter`, `nozzle_volume_type`, `state` (`PARKED`/`ACTIVATE`), `park_pin`, `active_pin`, `grab_valid_pin`, `activating_move`, `extruder_offset`, `switch_count`, `retry_count`, `error_count`, `pressure_advance` | Nozzle size (`0.4` / `0.6`) and hardware dock pins live directly on each extruder object. |
| `filament_motion_sensor e0_filament` .. `e3_filament` | `filament_detected`, `enabled` | Actual U1 sensor objects are `filament_motion_sensor`, not `filament_switch_sensor`. |
| `filament_feed left` / `filament_feed right` | `extruder0`/`1` (left), `extruder2`/`3` (right): `filament_detected`, `disable_auto`, `channel_state`, `channel_error`, `channel_action_state` | Observed `channel_state`: `load_finish`, `preload_finish`, `wait_insert` (manual direct-feed such as TPU when `disable_auto: true`). |
| `filament_detect` | `info[0..3]`: `VENDOR`, `MAIN_TYPE`, `SUB_TYPE`, `RGB_1`, `OFFICIAL`, `HOTEND_MIN_TEMP`, `HOTEND_MAX_TEMP`, `BED_TEMP` | Hardware RFID spool metadata per head. |
| `print_task_config` | `filament_type[4]`, `filament_sub_type[4]`, `filament_color_rgba[4]`, `filament_official[4]`, `filament_edit[4]`, `filament_soft[4]`, `extruder_map_table` | Active spool configuration mirror; `filament_color_rgba` entries are 8-hex-digit `RRGGBBAA` strings. |
| `led cavity_led` | `color_data: [[r, g, b, w]]` | Chamber light is on when any channel in `color_data` is `> 0`. |
| `temperature_sensor cavity` | `temperature`, `measured_min_temp`, `measured_max_temp` | Enclosure temperature in Celsius. |
| `exception_manager` | `exceptions: []` | Active firmware exception queue. |
| `motion_report` | `live_extruder_velocity`, `live_velocity`, `live_position` | `live_extruder_velocity` is used for extrusion-active detection (`> 0.05 mm/s`). |
| `exclude_object` | `current_object`, `excluded_objects`, `objects` | Per-object tracking on multi-part plates. |

## Every Field the Cockpit Reads

The cockpit only reads. It asks `GET /printer/objects/query` for the objects below and sends the printer no command. Most fields are read in `cockpit/u1-telemetry.mjs`. A field that is missing becomes unknown, never a guess.

| Object | Fields the cockpit uses |
|---|---|
| `print_stats` | `state`, `filename`, `info.current_layer`, `info.total_layer`, `print_duration`, `total_duration`, `filament_used`, `exception` |
| `virtual_sdcard` | `progress`, `file_size`, `file_position` |
| `display_status` | `progress`, only when `virtual_sdcard.progress` is missing |
| `heater_bed` | `temperature`, `target` |
| `extruder` .. `extruder3` | `temperature`, `target`, `nozzle_diameter`, `state`, `park_pin`, `active_pin`, `grab_valid_pin`, `extruder_offset`, `switch_count`, `retry_count`, `error_count`, `pressure_advance` |
| `toolhead` | `extruder` (the active head) |
| `motion_report` | `live_extruder_velocity` |
| `filament_feed left` / `filament_feed right` | Per head: `channel_state`, `channel_error`, `channel_error_state`, `filament_detected`, `disable_auto`. If the firmware sends them: `material`, `filament_type`, `material_source`, `color_hex`, `filament_color` |
| `filament_motion_sensor e0_filament` .. `e3_filament` | `filament_detected`, `enabled` |
| `filament_detect` | `info[0..3]`: `VENDOR`, `MANUFACTURER`, `MAIN_TYPE`, `SUB_TYPE`, `SKU`, `RGB_1`, `OFFICIAL`, `HOTEND_MIN_TEMP`, `HOTEND_MAX_TEMP`, `BED_TEMP`, `FIRST_LAYER_TEMP`, `OTHER_LAYER_TEMP`, `DRYING_TEMP`, `DRYING_TIME` |
| `print_task_config` | `filament_type`, `filament_sub_type`, `filament_color_rgba`, `filament_official`, `filament_edit` |
| `exception_manager` | `exceptions`: for each one `id`, `index`, `code` and `message` |
| `temperature_sensor cavity` | `temperature` |
| `led cavity_led` | `color_data` |
| `exclude_object` | `current_object`, `excluded_objects` |
| `tmc2240 stepper_x`, `tmc2240 stepper_y` | `mcu_phase_offset`, `phase_offset_position`, `temperature`, `drv_status.sg_result` |
| `homing_precise_corexy` | `c_a_full_phase`, `c_b_full_phase`, `calibrated_origin` |
| `bed_mesh` | `profile_name`, `mesh_min`, `mesh_max`, `probed_matrix`, `mesh_matrix`, and in `profiles.default`: `points` and `mesh_params` |
| `configfile` | In `settings`: `nozzle_diameter` of each extruder, and `bed_mesh.fade_end` |
| `gcode_move` | Asked for, but no field is used yet |

`bed_mesh` and `configfile` are large, so the cockpit asks for them only now and then.

These objects are not in the saved capture `fixtures/u1/u1_hardware_snapshot_real.json`: `print_stats`, `virtual_sdcard`, `display_status`, `heater_bed`, `motion_report`, `exception_manager`, `temperature_sensor cavity`, `led cavity_led`, `exclude_object`, `configfile`. Check their field names in the cockpit code and its tests.

Two more reads fetch files, not objects: `GET /server/files/list?root=gcodes` (`path`, `size`, `modified`) and `GET /server/files/gcodes/<file>` for the print file being checked.

## Verified Read-Only Camera & Screen Endpoints (HTTP `:80`)

Verified on Extended Firmware `2.1.2-paxx12-25`. Unmodified stock firmware may not have them.

- `GET /webcam/snapshot.jpg`: `1920x1080` JPEG (about `148 to 218 KB`)
- `GET /webcam/stream.mjpg`: `1920x1080` multipart MJPEG stream
- `GET /webcam/stream.h264`: raw Annex-B `1920x1080` full-range `yuvj420p` H.264 (about `1.77 Mbps`, 2s GOP)
- `GET /screen/snapshot`: `480x320` PNG touchscreen mirror (mask top 12% server-side; never record or embed in receipts)

## How the Cockpit Reads These Fields

- **Feeder state:** `channel_error` and `channel_error_state` come first, so a channel with an error is never shown as loaded, even at `load_finish`. `load_start`, `load_heating`, `load_feeding`, `preload_prepare` and similar states mean that filament is moving.
- **Direct-fed spools** (`disable_auto: true` with `wait_insert`): only the toolhead motion sensor counts. `filament_detected: true` means loaded. A missing reading means unknown, never empty.
- **Progress:** `virtual_sdcard.progress`, or `display_status.progress` when that is missing.
- **CoreXY origin:** only from `tmc2240 stepper_x` and `tmc2240 stepper_y`. Hardware with other drivers, such as `mclib`, has no drift reading.
- **Exceptions:** every active one is listed with its code, such as `530-0-27`. Only a `523` toolhead detach raises the detach alert.
