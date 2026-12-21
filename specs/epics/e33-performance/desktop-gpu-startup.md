# Primary GPU startup

Desktop sessions initialize the primary scanout GPU by default. Secondary GPU
EGL and shader stacks are enabled only with `ESWM_ENABLE_HYBRID_GPU=1`.
This reduces desktop RSS while keeping an explicit path for multi-GPU
compositor imports and external-monitor setups. NVIDIA games remain client
processes and may use their own Vulkan device. Verify startup selection and
run the full Rust test, build and Clippy gates.
