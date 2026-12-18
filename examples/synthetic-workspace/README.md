# SYNTHETIC DEMO WORKSPACE

This directory is **synthetic demo data** for trying ECHOFORGE safely. It is not a real project and its contents are invented. It contains no credentials, no real configuration and no personal information.

It is safe to enroll it in a demo store:

```bash
echoforge workspace add examples/synthetic-workspace --name "Synthetic Demo" --consent
```

ECHOFORGE will not read these files during enrollment. The demo files are here so later milestones (observation, snapshots, drift) have deterministic, harmless changes to show. Never mix this directory with your real workspace.
