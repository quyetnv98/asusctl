# asusctl

> The command-line client for the `asusd` daemon

> [!NOTE]
> This is the `ga502iu` branch, trimmed for the ROG Zephyrus G15 GA502IU. Only the commands below exist.

`asusctl` talks to the `asusd` system daemon over D-Bus. Run `asusctl info` to check the daemon is reachable and see basic system information.

All examples assume `asusd.service` is running. If a command reports an error, check the daemon logs:

```bash
sudo journalctl -b -u asusd
```

## Contents

- [info](#info)
- [profile](#profile)
- [battery](#battery)
- [fan-curve](#fan-curve)
- [leds](#leds)
- [aura](#aura)
- [armoury](#armoury)

## info

Show the program version and system information, and list what your laptop supports.

```bash
asusctl info
asusctl info --show-supported
```

| Option | Description |
|---|---|
| `--show-supported` | List the supported core functions, platform properties, keyboard brightness levels and the current keyboard power states |

## profile

Platform profile management. The platform profile controls the power/thermal behaviour of the laptop and is mapped to the kernel's `platform_profile` interface.

```bash
asusctl profile list            # list available profiles
asusctl profile get             # active profile, plus AC and battery profiles
asusctl profile set Performance # set the current profile
asusctl profile next            # cycle to the next profile
```

Available profiles:

> [!NOTE]
> Available profiles vary by laptop and kernel support. The table below lists those that may be present. Run `asusctl profile list` to see the profiles your system actually exposes.

| Profile | Description |
|---|---|
| `Balanced` | Default profile |
| `Performance` | Maximum performance, higher fan speed |
| `Quiet` | Lower fan speed, reduced performance |
| `LowPower` | Lowest power draw |
| `Custom` | Uses the custom fan curve of the same name |

Profile names are case-insensitive. The AC and battery profiles can be set independently with `-a` and `-b`, which makes `asusd` switch profiles automatically when the power source changes:

```bash
asusctl profile set Quiet -b        # profile to use on battery
asusctl profile set Performance -a  # profile to use on AC
```

| Subcommand | Description |
|---|---|
| `list` | List the available profiles |
| `get` | Show the active profile, the AC profile, and the battery profile |
| `set <profile>` | Set the profile |
| `next` | Switch to the next profile in the list |

| Option | Description |
|---|---|
| `-a`, `--ac` | With `set`: also set the profile to use while on AC power |
| `-b`, `--battery` | With `set`: also set the profile to use while on battery power |

## battery

Battery charge control.

```bash
asusctl battery info         # show the current charge limit
asusctl battery limit 80     # stop charging at 80%
asusctl battery oneshot      # one-shot full charge to 100%
asusctl battery oneshot 90   # one-shot charge to 90%
```

| Subcommand | Description |
|---|---|
| `info` | Show the current battery charge limit |
| `limit <20-100>` | Set the charge limit percentage |
| `oneshot [percent]` | Perform a one-shot full charge; an optional target percent overrides the default of 100 |

## fan-curve

Custom fan curves are only supported on specific models. The data format is a comma-separated list of exactly 8 points in the form `30c:1%,49c:2%,...`, where each point is a temperature in degrees Celsius followed by a fan speed. If the `%` is omitted the fan speed range is 0-255. Temperatures and fan speeds must be non-decreasing along the curve, and temperatures above 100 °C are not recommended.

```bash
asusctl fan-curve --mod-profile Balanced --data 30c:1%,49c:2%,59c:3%,69c:4%,79c:31%,89c:49%,99c:56%,100c:58%
asusctl fan-curve --mod-profile Balanced --fan cpu --data 30c:1%,49c:2%,59c:3%,69c:4%,79c:31%,89c:49%,99c:56%,100c:58%
```

There are three fan profiles (Quiet, Balanced, and Performance), each linked to the platform profile of the same name. Enable or disable them:

```bash
asusctl fan-curve --mod-profile Balanced --enable-fan-curves true
asusctl fan-curve --mod-profile Balanced --enable-fan-curve true --fan cpu
asusctl fan-curve --mod-profile Balanced --default
asusctl fan-curve --get-enabled
```

If no profile is activated manually, the fan curve from the BIOS is used.

| Option | Description |
|---|---|
| `--mod-profile <profile>` | The profile to modify. When given without any other option, prints the current curve data for that profile |
| `--data <points>` | Set the fan curve data; requires `--mod-profile` |
| `--fan <cpu\|gpu>` | Select the fan to modify; defaults to `cpu`. Required by `--enable-fan-curve` |
| `--enable-fan-curves <true\|false>` | Enable or disable all fan curves of a profile; requires `--mod-profile` |
| `--enable-fan-curve <true\|false>` | Enable or disable a single fan curve; requires `--mod-profile` and `--fan` |
| `--default` | Set the active profile's fan curves back to the defaults |
| `--get-enabled` | Print the fan curve data of the active profile |

## leds

Keyboard backlight brightness control.

```bash
asusctl leds set high    # brightness levels: off, low, med, high
asusctl leds get         # show the current brightness
asusctl leds next        # cycle to the next brightness level
asusctl leds prev        # cycle to the previous brightness level
```

| Subcommand | Description |
|---|---|
| `set <off\|low\|med\|high>` | Set the keyboard brightness level |
| `get` | Show the current keyboard brightness |
| `next` | Toggle to the next brightness level |
| `prev` | Toggle to the previous brightness level |

## aura

The GA502IU keyboard (USB `0b05:1866`) has a single-colour backlight, so there are no RGB effects or zones. Only the backlight power states of the `Keyboard` zone can be changed. Brightness is set with [leds](#leds).

```bash
asusctl aura power                      # show the current power states
asusctl aura power --awake true         # backlight on while the laptop is awake
asusctl aura power --sleep false        # backlight off while suspended
asusctl aura power --boot false         # backlight off during boot and shutdown
```

| Option | Description |
|---|---|
| `--awake <true\|false>` | Backlight on while awake |
| `--boot <true\|false>` | Backlight on during boot and shutdown (this keyboard has one bit for both) |
| `--sleep <true\|false>` | Backlight on while suspended |

Options that are not given keep their current value.

## armoury

Read and write firmware attributes exposed by the `asus-armoury` kernel driver. Run `asusctl armoury list` to see the attributes supported by your laptop.

On the GA502IU these are `boot_sound`, `charge_mode` and `panel_overdrive`.

```bash
asusctl armoury list                  # list supported firmware attributes
asusctl armoury get panel_overdrive   # read an attribute
asusctl armoury set boot_sound 0      # set an attribute
asusctl armoury set boot_sound -1     # reset an attribute to its default
```

| Subcommand | Description |
|---|---|
| `list` | List all firmware attributes supported by `asus-armoury` |
| `get <property>` | Get the value of a firmware attribute |
| `set <property> <value>` | Set a firmware attribute; a value of `-1` resets it to the default |

## Something not working?

See the [FAQ](../faq/general.md) for common issues. In most cases the answer is in the `asusd` logs:

```bash
sudo journalctl -b -u asusd
```
