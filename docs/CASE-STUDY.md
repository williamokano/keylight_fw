# Case study: fixing a one-shot Wi-Fi reconnect bug by reverse engineering

> Reproducing a real firmware bug in emulation, pointing at the exact instruction, and
> validating a patch — before touching the hardware. A worked example of rescuing
> "abandonware/abandonhardware" from becoming e-waste.

## The symptom

An Elgato Key Light (MK.1, firmware 1.0.3-222) drops off Wi-Fi on certain routers and
**never reconnects on its own** — only a power cycle brings it back. Elgato's own release
notes show they chased "becomes unresponsive" issues before; this is a related, still-open
case on a now-discontinued product.

## Root cause (pinned to one instruction)

The HomeKit job loop (`FUN_300003ae`, SDRAM `0x30000000`) drives a reconnect timer, a struct
`{ start, interval, enabled }`:

- **fire** (`FUN_3000034e`): `enabled && (now - start) > interval`.
- after firing, the loop runs one reconnect attempt and then calls `FUN_30000346(timer)` =
  `memset(timer, 0, 0xC)`, which clears `enabled` → the timer is **one-shot**.
- re-arm (`FUN_30000380`) happens **only** when a disconnect event posts job `0x1b` with a
  4-byte payload. The attempt's own result (`FUN_300000be(0x1b, result, 0, 0)`, zero payload)
  does **not** re-arm.

So a single drop schedules **one** reconnect attempt; if it fails (e.g. the AP is briefly
unavailable during band-steering / a group-rekey), nothing retries, and the SDK's own
auto-reconnect (in the app image's rtw driver) has already exhausted its finite count. Offline until power-cycle.

The single bad instruction is the call at **`0x30000434`**: `bl 0x30000346` (bytes
`ff f7 87 ff`) — "disable the timer after one attempt".

## Reproducing it in emulation (no hardware)

`emulator/rehost.py` is a function-level re-host (Unicorn). It loads the **real** SDRAM image
and executes the **real** timer machine code — `FUN_3000034e`, `FUN_30000346`,
`FUN_30000380` — stubbing only `memset` and the ms clock on the host (so no Realtek ROM is
needed). It drives the exact lifecycle the loop drives:

```
arm (disconnect event) -> clock advances -> timer fires -> run the 0x30000434 decision
-> clock advances -> is the timer still alive?
```

Running the **original** image with the link still down:

```
t=  1000  disconnect event -> arm(timer, start=1000, interval=5000)
t=  7000  fired? True   (<- timer FIRES: one reconnect attempt)
t=  7000  decision ran with link DOWN
t= 20000  fired again? False
[REPRODUCED] one-shot bug: the timer is disabled and never fires again.
```

That `fired again? False` is the bug, reproduced from the shipped bytes.

## The fix

Redirect the call at `0x30000434` from `FUN_30000346` (disable) to our own
`reconnect_followup`, appended at the end of the image (`0x30088000`). It reads the link
state straight from the lwip netif and decides:

```rust
if wifi_connected() { disable(timer); }           // healthy: original one-shot
else { arm_timer(timer, now(), 5000); }           // still down: retry in 5s
```

`wifi_connected()` is `netif = *(u32*)0x300010ac; netif != 0 && *(u32*)(netif+4) != 0` — a
non-zero DHCP IPv4 address. (Found via the trivial accessor `FUN_3001394a(netif) = netif+4`
and `FUN_30000fbc`, which treats an all-zero IP as "AUTOIP".) This netif layout is **recovered
statically and validated only against a synthetic netif in emulation — not yet confirmed on real
silicon**; if the offset is wrong on the device, the fix would mis-decide the link state.

## Validating the fix in emulation (same harness, patched image)

```
# still disconnected -> keeps retrying
t= 20000  fired again? True
[FIX OK] still disconnected -> timer re-armed, the loop will retry.

# reconnected -> stops (no storm)
t= 20000  fired again? False
[FIX OK] reconnected -> timer disabled, no reconnect storm when healthy.
```

Run it all with `emulator/run_case_study.sh`. This is the pre-flash confidence: the real
machine code, the real divergence, before ever writing to the light.

## Hardware reproduction: honest limits

We tried to force the bug on the real light (via a ZTE router helper, with a wired observer
so our access never dropped). Three realistic scenarios, all with the same outcome:

| forced scenario | result |
|---|---|
| clean AP off/on (2.5 min) | self-recovered in ~14 s |
| long AP outage (6 min) | self-recovered in ~20 s |
| wrong AP password / 4-way handshake failure (2.5 min) | self-recovered in ~15 s |

The firmware's reconnect is **robust** for all of these — including auth failure, which we
expected to hit the give-up path. The Realtek SDK auto-reconnect (in the app image's rtw driver) keeps retrying and
recovers; the app's one-shot path is never the deciding factor in these cases.

**Honest course-correction:** the one-shot weakness we found in the app layer is real code,
but we have **not** proven it is the cause of the field symptom ("never reconnects until a
power cycle"). None of the forced failures reproduced it. The real trigger is rarer and
intermittent.

**Correction (observed on the owner's network).** An earlier draft guessed the trigger was an
exotic router feature (PMF/802.11w SA-Query, a group-key rekey, or MU-MIMO on multi-antenna
APs) and that a dedicated WPA2-AES 2.4 GHz SSID would remove the triggering class. That is
**wrong**: the light runs on exactly such an ordinary WPA2-AES 2.4 GHz network (no PMF, no
band-steering) and the "never reconnects" symptom **still occurs there**. So there is **no
network-side setting that avoids it**, and the exotic-feature theory is weakened — the trigger
is some intermittent, ordinary event (a brief AP drop, a router-side deauth, a DHCP/key rekey)
that the forced tests don't reproduce, reaching the app's one-shot path.

Implication: if the field bug is a driver hang, the app-layer patch may not fix it (the
reconnect attempt would wedge too). The emulator proves the patch fixes the one-shot case;
it does **not** prove the field symptom is that case, and the root cause remains open.

So the "never reconnects until power-cycle" symptom is **not** a generic disconnect: it is a
specific, intermittent condition on this router (a particular deauth reason / group-rekey
failure / associate-then-drop) that reaches the app's one-shot reconnect path when the SDK
layer has disengaged. It can't be forced cleanly from software (it would need Wi-Fi frame
injection or the exact failing event).

Consequences for validation:
- The **emulator** (running the real machine code of the exact failing path) stays the
  rigorous proof that the original gives up and the patch re-arms.
- **Hardware validation is long-term, not on-demand:** leave `kl-tool watch` running for days
  and capture a real drop-that-doesn't-recover before the patch; after flashing, the same
  wild event should self-recover.

## From emulation to hardware

- `kl-patcher` produces the patched image; the detour carries a `KLFX` marker the patcher
  verifies. The Ed25519 signature is invalidated (we have no private key).
- Flashing needs the HTTP signature bypass — `POST /elgato/uart` with `ATSE` poking the
  verifier `FUN_3004a1b0` to return 0. See `docs/FLASHING.md`. This step is still
  experimental (untested on RTL8195A) and guarded off by default.
- `kl-tool dump` (ATSD over HTTP) can back up small per-device regions (config/keys) as a
  safeguard; a full image dump needs a SOIC-8 clip on the flash chip — SWD on J6 is unresponsive on
  this unit (`ATSJ` shows the port is software-controllable, but the DAP never attaches).

## Phase 2: a full virtual light

Running the whole firmware (its HTTP server over lwip, reachable with `curl`, LED state as a
host variable) is classic **high-level re-hosting**. The Realtek **ROM is already dumped** (via
`ATSD` over the console — no SWD needed), so what remains is peripheral models (flash controller,
I²C LED driver, timers) and an lwip↔TAP bridge. Renode or a HALucinator-style HLE is the right
tool. The function-level harness here is the first step. (For testing `kl-tool` itself, a mock
HTTP "fake light" is far cheaper than full re-hosting.)

## Why this matters

The light works; without a tiny firmware fix a flaky router can turn it into e-waste. This is
a repeatable method — extract, re-host, pin the bug, patch, validate — for keeping
discontinued hardware alive.
