#![allow(static_mut_refs)]

const TRACK_SAMPLES: usize = 1500;
const RAIN_COUNT: usize = 900;
const TRAFFIC_COUNT: usize = 220;
const MAX_SPARKS: usize = 180;

// Track frame table: per sample -> [px, py, pz, tx, ty, tz, nx, ny, nz, bx, by, bz]
static mut TRACK_FRAMES: [f32; TRACK_SAMPLES * 12] = [0.0; TRACK_SAMPLES * 12];

// Rain buffers: offsets (3 floats/drop) and output line vertices (6 floats/drop)
static mut RAIN_OFFSETS: [f32; RAIN_COUNT * 3] = [0.0; RAIN_COUNT * 3];
static mut RAIN_VERTS: [f32; RAIN_COUNT * 6] = [0.0; RAIN_COUNT * 6];

// Flying traffic: per vehicle -> [axis, dir, alt, lane, pos, speed] (6 floats)
// Output: 4x4 column-major matrices (16 floats/vehicle) directly for Three.js InstancedMesh!
static mut TRAFFIC_STATE: [f32; TRAFFIC_COUNT * 6] = [0.0; TRAFFIC_COUNT * 6];
static mut TRAFFIC_MATRICES: [f32; TRAFFIC_COUNT * 16] = [0.0; TRAFFIC_COUNT * 16];

// Sparks: positions (3 floats/spark), velocities (3 floats/spark), life (1 float/spark)
static mut SPARK_POS: [f32; MAX_SPARKS * 3] = [0.0; MAX_SPARKS * 3];
static mut SPARK_VEL: [f32; MAX_SPARKS * 3] = [0.0; MAX_SPARKS * 3];
static mut SPARK_LIFE: [f32; MAX_SPARKS] = [0.0; MAX_SPARKS];
static mut SPARK_CURSOR: usize = 0;

// Scratch PRNG (xorshift32) for zero-allocation spark scatter
static mut RNG_STATE: u32 = 0x9E37_79B9;
#[inline(always)]
fn rand01() -> f32 {
    unsafe {
        let mut x = RNG_STATE;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        RNG_STATE = x;
        (x as f32) * (1.0 / 4294967296.0)
    }
}

// Shared player physics state struct layout (flat f32 array for trivial JS read/write)
// [0]=t, [1]=lateral, [2]=latVel, [3]=speedKmh, [4]=boostMeter, [5]=boostTimer,
// [6]=driftCharge, [7]=isDrifting(0/1), [8]=wallHitShake, [9]=visualRoll,
// [10]=visualPitch, [11]=visualYaw, [12]=eventFlags
// eventFlags bitmask: 1=wallHardHit, 2=wallScrape, 4=fellOff, 8=driftTurbo, 16=manualBoost
static mut PLAYER_STATE: [f32; 16] = [0.0; 16];

// Sampled frame output scratch: [px,py,pz, tx,ty,tz, nx,ny,nz, bx,by,bz]
static mut SAMPLE_OUT: [f32; 12] = [0.0; 12];

#[no_mangle]
pub extern "C" fn get_track_frames_ptr() -> *mut f32 {
    unsafe { TRACK_FRAMES.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_rain_offsets_ptr() -> *mut f32 {
    unsafe { RAIN_OFFSETS.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_rain_verts_ptr() -> *mut f32 {
    unsafe { RAIN_VERTS.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_traffic_state_ptr() -> *mut f32 {
    unsafe { TRAFFIC_STATE.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_traffic_matrices_ptr() -> *mut f32 {
    unsafe { TRAFFIC_MATRICES.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_spark_pos_ptr() -> *mut f32 {
    unsafe { SPARK_POS.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_player_state_ptr() -> *mut f32 {
    unsafe { PLAYER_STATE.as_mut_ptr() }
}

#[no_mangle]
pub extern "C" fn get_sample_out_ptr() -> *mut f32 {
    unsafe { SAMPLE_OUT.as_mut_ptr() }
}

#[inline(always)]
fn sample_frame_internal(t: f32) -> [f32; 12] {
    let mut wrapped = t % 1.0;
    if wrapped < 0.0 {
        wrapped += 1.0;
    }
    let f = wrapped * (TRACK_SAMPLES as f32);
    let i0 = (f as usize) % TRACK_SAMPLES;
    let i1 = (i0 + 1) % TRACK_SAMPLES;
    let a = f - (f as i32 as f32);
    let b0 = i0 * 12;
    let b1 = i1 * 12;

    unsafe {
        let px = TRACK_FRAMES[b0] + (TRACK_FRAMES[b1] - TRACK_FRAMES[b0]) * a;
        let py = TRACK_FRAMES[b0 + 1] + (TRACK_FRAMES[b1 + 1] - TRACK_FRAMES[b0 + 1]) * a;
        let pz = TRACK_FRAMES[b0 + 2] + (TRACK_FRAMES[b1 + 2] - TRACK_FRAMES[b0 + 2]) * a;

        let mut tx = TRACK_FRAMES[b0 + 3] + (TRACK_FRAMES[b1 + 3] - TRACK_FRAMES[b0 + 3]) * a;
        let mut ty = TRACK_FRAMES[b0 + 4] + (TRACK_FRAMES[b1 + 4] - TRACK_FRAMES[b0 + 4]) * a;
        let mut tz = TRACK_FRAMES[b0 + 5] + (TRACK_FRAMES[b1 + 5] - TRACK_FRAMES[b0 + 5]) * a;
        let tl = (tx * tx + ty * ty + tz * tz).sqrt().max(1e-6);
        tx /= tl;
        ty /= tl;
        tz /= tl;

        let mut nx = TRACK_FRAMES[b0 + 6] + (TRACK_FRAMES[b1 + 6] - TRACK_FRAMES[b0 + 6]) * a;
        let mut ny = TRACK_FRAMES[b0 + 7] + (TRACK_FRAMES[b1 + 7] - TRACK_FRAMES[b0 + 7]) * a;
        let mut nz = TRACK_FRAMES[b0 + 8] + (TRACK_FRAMES[b1 + 8] - TRACK_FRAMES[b0 + 8]) * a;
        // Gram-Schmidt orthogonalization against tangent
        let dot = nx * tx + ny * ty + nz * tz;
        nx -= tx * dot;
        ny -= ty * dot;
        nz -= tz * dot;
        let nl = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
        nx /= nl;
        ny /= nl;
        nz /= nl;

        // Binormal = T x N
        let mut bx = ty * nz - tz * ny;
        let mut by = tz * nx - tx * nz;
        let mut bz = tx * ny - ty * nx;
        let bl = (bx * bx + by * by + bz * bz).sqrt().max(1e-6);
        bx /= bl;
        by /= bl;
        bz /= bl;

        [px, py, pz, tx, ty, tz, nx, ny, nz, bx, by, bz]
    }
}

#[no_mangle]
pub extern "C" fn sample_track_frame(t: f32) {
    let res = sample_frame_internal(t);
    unsafe {
        SAMPLE_OUT = res;
    }
}

#[no_mangle]
pub extern "C" fn step_rain(dt: f32, cam_x: f32, cam_y: f32, cam_z: f32, speed_norm: f32) {
    let fall = 78.0 * dt;
    let dz = (22.0 + speed_norm * 70.0) * dt;
    let streak_z = (0.55 + speed_norm * 1.15) * 0.22;

    unsafe {
        for i in 0..RAIN_COUNT {
            let o = i * 3;
            let rx = RAIN_OFFSETS[o];
            let mut ry = RAIN_OFFSETS[o + 1] - fall;
            let mut rz = RAIN_OFFSETS[o + 2] + dz;
            if ry < -38.0 {
                ry += 76.0;
            }
            if rz > 14.0 {
                rz -= 108.0;
            }
            RAIN_OFFSETS[o + 1] = ry;
            RAIN_OFFSETS[o + 2] = rz;

            let wx = cam_x + rx;
            let wy = cam_y + ry;
            let wz = cam_z + rz;
            let v = i * 6;
            RAIN_VERTS[v] = wx;
            RAIN_VERTS[v + 1] = wy;
            RAIN_VERTS[v + 2] = wz;
            RAIN_VERTS[v + 3] = wx;
            RAIN_VERTS[v + 4] = wy + 1.05;
            RAIN_VERTS[v + 5] = wz - streak_z;
        }
    }
}

#[no_mangle]
pub extern "C" fn step_traffic(dt: f32) {
    unsafe {
        for i in 0..TRAFFIC_COUNT {
            let s = i * 6;
            let axis = TRAFFIC_STATE[s];
            let alt = TRAFFIC_STATE[s + 2];
            let lane = TRAFFIC_STATE[s + 3];
            let mut pos = TRAFFIC_STATE[s + 4] + TRAFFIC_STATE[s + 5] * dt;
            if pos > 720.0 {
                pos = -720.0;
            } else if pos < -720.0 {
                pos = 720.0;
            }
            TRAFFIC_STATE[s + 4] = pos;

            let m = i * 16;
            if axis < 0.5 {
                // Rotated 90 deg around Y: basis X=(0,0,-1), Y=(0,1,0), Z=(1,0,0)
                TRAFFIC_MATRICES[m] = 0.0;
                TRAFFIC_MATRICES[m + 1] = 0.0;
                TRAFFIC_MATRICES[m + 2] = -1.0;
                TRAFFIC_MATRICES[m + 3] = 0.0;
                TRAFFIC_MATRICES[m + 4] = 0.0;
                TRAFFIC_MATRICES[m + 5] = 1.0;
                TRAFFIC_MATRICES[m + 6] = 0.0;
                TRAFFIC_MATRICES[m + 7] = 0.0;
                TRAFFIC_MATRICES[m + 8] = 1.0;
                TRAFFIC_MATRICES[m + 9] = 0.0;
                TRAFFIC_MATRICES[m + 10] = 0.0;
                TRAFFIC_MATRICES[m + 11] = 0.0;
                TRAFFIC_MATRICES[m + 12] = pos + 40.0;
                TRAFFIC_MATRICES[m + 13] = alt;
                TRAFFIC_MATRICES[m + 14] = lane + 30.0;
                TRAFFIC_MATRICES[m + 15] = 1.0;
            } else {
                // Identity rotation
                TRAFFIC_MATRICES[m] = 1.0;
                TRAFFIC_MATRICES[m + 1] = 0.0;
                TRAFFIC_MATRICES[m + 2] = 0.0;
                TRAFFIC_MATRICES[m + 3] = 0.0;
                TRAFFIC_MATRICES[m + 4] = 0.0;
                TRAFFIC_MATRICES[m + 5] = 1.0;
                TRAFFIC_MATRICES[m + 6] = 0.0;
                TRAFFIC_MATRICES[m + 7] = 0.0;
                TRAFFIC_MATRICES[m + 8] = 0.0;
                TRAFFIC_MATRICES[m + 9] = 0.0;
                TRAFFIC_MATRICES[m + 10] = 1.0;
                TRAFFIC_MATRICES[m + 11] = 0.0;
                TRAFFIC_MATRICES[m + 12] = lane + 40.0;
                TRAFFIC_MATRICES[m + 13] = alt;
                TRAFFIC_MATRICES[m + 14] = pos + 30.0;
                TRAFFIC_MATRICES[m + 15] = 1.0;
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn spawn_sparks(
    ox: f32, oy: f32, oz: f32,
    tx: f32, ty: f32, tz: f32,
    nx: f32, ny: f32, nz: f32,
    bx: f32, by: f32, bz: f32,
    count: i32,
) {
    unsafe {
        for _ in 0..count {
            let idx = SPARK_CURSOR;
            SPARK_CURSOR = (SPARK_CURSOR + 1) % MAX_SPARKS;
            let p = idx * 3;
            SPARK_POS[p] = ox + (rand01() - 0.5) * 0.6;
            SPARK_POS[p + 1] = oy + (rand01() - 0.5) * 0.4;
            SPARK_POS[p + 2] = oz + (rand01() - 0.5) * 0.6;

            let back = -18.0 - rand01() * 25.0;
            let up = 4.0 + rand01() * 10.0;
            let side = (rand01() - 0.5) * 18.0;

            SPARK_VEL[p] = tx * back + nx * up + bx * side;
            SPARK_VEL[p + 1] = ty * back + ny * up + by * side;
            SPARK_VEL[p + 2] = tz * back + nz * up + bz * side;
            SPARK_LIFE[idx] = 0.28 + rand01() * 0.25;
        }
    }
}

#[no_mangle]
pub extern "C" fn step_sparks(dt: f32) {
    unsafe {
        for i in 0..MAX_SPARKS {
            if SPARK_LIFE[i] > 0.0 {
                SPARK_LIFE[i] -= dt;
                let p = i * 3;
                SPARK_POS[p] += SPARK_VEL[p] * dt;
                SPARK_POS[p + 1] += SPARK_VEL[p + 1] * dt;
                SPARK_POS[p + 2] += SPARK_VEL[p + 2] * dt;
            } else {
                SPARK_POS[i * 3 + 1] = -9999.0;
            }
        }
    }
}

// PLAYER_STATE layout (16 f32s):
// [0]=t, [1]=lateral, [2]=carAngle (rad relative to track), [3]=speedKmh, [4]=boostMeter, [5]=boostTimer,
// [6]=driftCharge, [7]=driftDir (-1, 0, +1), [8]=steerSmooth (-1..1),
// [9]=visualRoll, [10]=visualPitch, [11]=visualYaw, [12]=eventFlags, [13]=driftTier (0..3)
// eventFlags bitmask:
//   1=wallHardHit, 2=wallScrape, 4=fellOff, 8=driftTurboT1, 16=manualBoost, 32=driftTurboT2, 64=driftTurboT3, 128=driftStart

#[no_mangle]
pub extern "C" fn step_player_physics(
    dt: f32,
    accel: f32,
    brake: f32,
    steer: f32,
    drift_held: i32,
    boost_held: i32,
    has_barrier: i32,
    margin: f32,
    half_width: f32,
    track_length: f32,
    kmh_to_units: f32,
    max_base_kmh: f32,
    max_boost_kmh: f32,
) {
    unsafe {
        let mut t = PLAYER_STATE[0];
        let mut lateral = PLAYER_STATE[1];
        let mut car_angle = PLAYER_STATE[2]; // Continuous heading angle (rad) — car actually steers & holds its line!
        let mut speed_kmh = PLAYER_STATE[3];
        let mut boost_meter = PLAYER_STATE[4];
        let mut boost_timer = PLAYER_STATE[5];
        let mut drift_charge = PLAYER_STATE[6];
        let mut drift_dir = PLAYER_STATE[7];
        let mut steer_smooth = PLAYER_STATE[8];
        let mut v_roll = PLAYER_STATE[9];
        let mut v_pitch = PLAYER_STATE[10];
        let mut v_yaw = PLAYER_STATE[11];
        let mut events: i32 = 0;

        // Manual Plasma Boost (Space)
        if boost_held != 0 && boost_meter >= 18.0 && boost_timer <= 0.05 {
            boost_timer = 1.25;
            boost_meter = (boost_meter - 28.0).max(0.0);
            events |= 16;
        }
        if boost_timer > 0.0 {
            boost_timer = (boost_timer - dt).max(0.0);
        }
        let is_boosting = boost_timer > 0.0;

        let prev_speed_kmh = speed_kmh;

        // Smooth arcade acceleration & braking (preserving anti-grav boost feel)
        let target_max = if is_boosting { max_boost_kmh } else { max_base_kmh };
        let pitch_target: f32;
        if is_boosting {
            speed_kmh += (target_max - speed_kmh) * (1.0 - (-5.0 * dt).exp());
            pitch_target = 0.068;
        } else if accel > 0.5 {
            let accel_rate = 225.0 * (1.0 - 0.28 * (speed_kmh / max_base_kmh));
            speed_kmh = (speed_kmh + accel_rate * dt).min(target_max);
            pitch_target = 0.032;
        } else if brake > 0.5 {
            speed_kmh = (speed_kmh - 480.0 * dt).max(0.0);
            pitch_target = -0.068;
        } else {
            speed_kmh = (speed_kmh - 82.0 * dt).max(0.0);
            pitch_target = 0.0;
        }
        if !is_boosting && speed_kmh > max_base_kmh {
            speed_kmh -= 155.0 * dt;
        }

        // --- CAMIÓN-DE-NIEVE INSPIRED BICYCLE + LATERAL-GRIP DRIFT PHYSICS ---
        // Persisted local sideways drift velocity (lat_slip) in PLAYER_STATE[14]
        let mut lat_slip = PLAYER_STATE[14];
        let fwd_spd = speed_kmh * kmh_to_units;
        let max_fwd_base = max_base_kmh * kmh_to_units;

        // 1) Speed-sensitive steering wheel (agile in slow corners, rock-solid at top speed!)
        let max_steer = 0.56 * (1.0 - (fwd_spd / (max_fwd_base * 1.12)).min(0.55));
        let steer_target = steer * max_steer;
        steer_smooth += (steer_target - steer_smooth) * (dt * 7.5).min(1.0);

        // 2) Handbrake / Drift-Lock with 3-tier turbo charge
        let can_drift = drift_held != 0 && speed_kmh > 155.0;
        if can_drift {
            if drift_dir.abs() < 0.5 {
                if steer.abs() > 0.1 {
                    drift_dir = if steer > 0.0 { 1.0 } else { -1.0 };
                    events |= 128;
                } else if lat_slip.abs() > 2.5 {
                    drift_dir = if lat_slip > 0.0 { -1.0 } else { 1.0 };
                    events |= 128;
                }
            }
            if drift_dir.abs() > 0.5 || lat_slip.abs() > 3.0 {
                let charge_rate = if lat_slip.abs() > 4.0 { 1.35 } else { 0.9 };
                drift_charge += dt * charge_rate;
                boost_meter = (boost_meter + 18.0 * dt).min(100.0);
            }
            // Subtle handbrake speed scrub (just like Camión-de-Nieve: helps tuck the nose into tight corners!)
            if !is_boosting {
                speed_kmh = (speed_kmh - 48.0 * dt).max(120.0);
            }
        } else {
            if drift_dir.abs() > 0.5 {
                if drift_charge >= 1.65 {
                    boost_timer = boost_timer.max(1.45);
                    boost_meter = (boost_meter + 24.0).min(100.0);
                    events |= 64;
                } else if drift_charge >= 0.95 {
                    boost_timer = boost_timer.max(1.0);
                    boost_meter = (boost_meter + 16.0).min(100.0);
                    events |= 32;
                } else if drift_charge >= 0.40 {
                    boost_timer = boost_timer.max(0.65);
                    boost_meter = (boost_meter + 10.0).min(100.0);
                    events |= 8;
                }
            }
            drift_dir = 0.0;
            drift_charge = 0.0;
        }
        let is_drifting = can_drift && (drift_dir.abs() > 0.5 || lat_slip.abs() > 3.0);
        let drift_tier: f32 = if !is_drifting {
            0.0
        } else if drift_charge >= 1.65 {
            3.0
        } else if drift_charge >= 0.95 {
            2.0
        } else if drift_charge >= 0.40 {
            1.0
        } else {
            0.0
        };

        // 3) Current velocity vector (vt, vb) in the track's local (Tangent, Binormal) plane
        let fx0 = car_angle.cos();
        let fb0 = car_angle.sin();
        let sx0 = -fb0;
        let sb0 = fx0;
        let mut vt = fx0 * fwd_spd + sx0 * lat_slip;
        let mut vb = fb0 * fwd_spd + sb0 * lat_slip;

        // 4) Road curvature rotates the track frame under our real momentum
        let cur = sample_frame_internal(t);
        let ahead = sample_frame_internal(t + 12.0 / track_length);
        let turn_rate = (ahead[3] * cur[9] + ahead[4] * cur[10] + ahead[5] * cur[11]) / 12.0;
        let d_road = turn_rate * vt.max(0.0) * 0.52 * dt;
        let cr = (-d_road).cos();
        let sr = (-d_road).sin();
        let vt_r = vt * cr - vb * sr;
        let vb_r = vt * sr + vb * cr;
        vt = vt_r;
        vb = vb_r;
        car_angle -= d_road;

        // 5) Bicycle-model yaw rate (exact Camión-de-Nieve feel: yaw = fwd * tan(steer) / WB, 1.45x on drift!)
        const WB: f32 = 12.0;
        let mut yaw = (fwd_spd * steer_smooth.tan()) / WB;
        if can_drift && fwd_spd > 10.0 {
            yaw *= 1.45;
        }
        car_angle += yaw * dt;
        // Clamp heading so you can pull off wide dramatic drifts without ever spinning 180° backwards
        car_angle = car_angle.clamp(-0.88, 0.88);

        // 6) Decompose momentum onto NEW car heading & apply real lateral grip decay!
        let fx1 = car_angle.cos();
        let fb1 = car_angle.sin();
        let sx1 = -fb1;
        let sb1 = fx1;
        let new_fwd = (vt * fx1 + vb * fb1).max(0.0);
        let mut new_lat = vt * sx1 + vb * sb1;

        // Lateral grip: 0.895 normal (crisp controlled slide), 0.955 handbrake drift (silky long slide!)
        let grip: f32 = if can_drift { 0.955 } else { 0.895 };
        new_lat *= grip.powf(dt * 60.0);
        // Keep forward speed synced with throttle/boost (don't stall out mid-drift)
        let blended_fwd = fwd_spd * 0.65 + new_fwd * 0.35;

        // 7) Reconstruct world track-plane velocity (out_vt, out_vb)
        let out_vt = (fx1 * blended_fwd + sx1 * new_lat).max(0.0);
        let mut out_vb = fb1 * blended_fwd + sb1 * new_lat;

        // Anti-Gravity Magnetic Edge Cushion on open-edge sections:
        // Softly resists outward drift near the lip so you can recover instead of falling by accident!
        if has_barrier == 0 && lateral.abs() > half_width - 2.2 {
            let edge_sign = if lateral >= 0.0 { 1.0 } else { -1.0 };
            let moving_outward = (out_vb >= 0.0) == (edge_sign >= 0.0);
            if moving_outward {
                out_vb *= 0.55;
                new_lat *= 0.75;
                car_angle -= edge_sign * 0.55 * dt;
            }
            if (steer * edge_sign) < -0.1 {
                car_angle -= edge_sign * 0.70 * dt;
            }
        }

        lateral += out_vb * dt;
        lat_slip = new_lat.clamp(-42.0, 42.0);

        // Barrier collision vs forgiving open-edge drop-off (hover-wing overhang = +1.85 units)
        let wall_sign = if lateral >= 0.0 { 1.0 } else { -1.0 };
        if has_barrier != 0 {
            if lateral.abs() >= margin {
                let impact_vel = if (out_vb >= 0.0) == (wall_sign >= 0.0) {
                    out_vb.abs()
                } else {
                    0.0
                };
                lateral = wall_sign * margin;
                if impact_vel > 4.5 {
                    let loss = (0.86 - impact_vel * 0.010).max(0.68);
                    speed_kmh = (speed_kmh * loss).max(100.0);
                    boost_timer *= 0.25;
                    // Smooth rail-grind alignment: tiny gentle nudge off the wall, ZERO pinball bounce!
                    car_angle = -wall_sign * (car_angle.abs() * 0.10).clamp(0.015, 0.045);
                    lat_slip = -wall_sign * 1.2;
                    drift_dir = 0.0;
                    drift_charge = 0.0;
                    events |= 1;
                } else {
                    if (car_angle >= 0.0) == (wall_sign >= 0.0) {
                        car_angle *= 0.22;
                    }
                    if (lat_slip >= 0.0) == (wall_sign >= 0.0) {
                        lat_slip *= 0.15;
                    }
                    speed_kmh = (speed_kmh - 210.0 * dt).max(100.0);
                    events |= 2;
                }
            }
        } else if lateral.abs() > half_width + 1.85 {
            drift_dir = 0.0;
            drift_charge = 0.0;
            lat_slip = 0.0;
            events |= 4;
        }

        // Visual orientation: nose points along true car_angle + subtle spring-like body roll from yaw & lateral slip!
        let acc = (speed_kmh - prev_speed_kmh) / dt.max(0.001);
        let t_yaw = -car_angle;
        let t_roll = (-yaw * fwd_spd * 0.0038 + lat_slip * 0.0065).clamp(-0.24, 0.24);
        let t_pitch = (pitch_target + acc * 0.00008).clamp(-0.09, 0.09);

        v_roll += (t_roll - v_roll) * (1.0 - (-9.5 * dt).exp());
        v_pitch += (t_pitch - v_pitch) * (1.0 - (-9.0 * dt).exp());
        v_yaw += (t_yaw - v_yaw) * (1.0 - (-13.0 * dt).exp());

        // Advance spline t along forward component
        t = (t + (out_vt * dt) / track_length) % 1.0;
        if t < 0.0 {
            t += 1.0;
        }

        PLAYER_STATE[0] = t;
        PLAYER_STATE[1] = lateral;
        PLAYER_STATE[2] = car_angle;
        PLAYER_STATE[3] = speed_kmh;
        PLAYER_STATE[4] = boost_meter;
        PLAYER_STATE[5] = boost_timer;
        PLAYER_STATE[6] = drift_charge;
        PLAYER_STATE[7] = drift_dir;
        PLAYER_STATE[8] = steer_smooth;
        PLAYER_STATE[9] = v_roll;
        PLAYER_STATE[10] = v_pitch;
        PLAYER_STATE[11] = v_yaw;
        PLAYER_STATE[12] = events as f32;
        PLAYER_STATE[13] = drift_tier;
        PLAYER_STATE[14] = lat_slip;
        PLAYER_STATE[15] = yaw;
    }
}
