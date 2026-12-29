# Lessons

Patterns captured after corrections, so the same mistake isn't repeated.

## Don't present an unverified hypothesis as a working mitigation (2026-12-27)

**What happened.** I wrote that the light was on a "dedicated WPA2/no-PMF SSID
which removes the triggering class" and called it the practical fix. The owner
corrected me: the light had **always** run on that ordinary network
(Nabucodonosor) and the bug occurred there the whole time. The "mitigation" was
the failing network.

**Why it was wrong.** I turned a *guess* about the trigger (exotic router
features → driver wedge) into a *recommended fix*, and never confirmed the light
ran on a "clean" network — it already did. Forced-disconnect tests self-recovered,
which I over-generalised into "the network class is safe."

**How to apply.**
- State the confidence: observed / measured / tested / **guessed**. Never let a
  guess graduate to a recommendation without evidence.
- Before claiming a mitigation works, check it against the actual failing
  environment — here, the owner's real network, which I never asked about.
- When the user corrects a factual claim, fix it everywhere it was repeated
  (README, docs, summaries, memory), not just in the reply.

## /elgato/uart has no HTTP return channel — confirm, don't assume (2026-12-27)

Verified live (always `200`, empty body) rather than inferring from the Mini
project. Device-specific claims get a live check when the device is reachable.
