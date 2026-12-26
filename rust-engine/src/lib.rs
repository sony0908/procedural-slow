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
    let fall = 95.0 * dt;
    let dz = (30.0 + speed_norm * 140.0) * dt;
    let streak_z = (1.4 + speed_norm * 4.5) * 0.25;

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
            RAIN_VERTS[v + 4] = wy + 1.8;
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
        let mut lat_vel = PLAYER_STATE[2];
        let mut speed_kmh = PLAYER_STATE[3];
        let mut boost_meter = PLAYER_STATE[4];
        let mut boost_timer = PLAYER_STATE[5];
        let mut drift_charge = PLAYER_STATE[6];
        let mut is_drifting = PLAYER_STATE[7] > 0.5;
        let mut wall_shake = (PLAYER_STATE[8] - 1.8 * dt).max(0.0);
        let mut v_roll = PLAYER_STATE[9];
        let mut v_pitch = PLAYER_STATE[10];
        let mut v_yaw = PLAYER_STATE[11];
        let mut events: i32 = 0;

        if boost_held != 0 && boost_meter >= 18.0 && boost_timer <= 0.05 {
            boost_timer = 1.25;
            boost_meter = (boost_meter - 28.0).max(0.0);
            events |= 16;
        }
        if boost_timer > 0.0 {
            boost_timer = (boost_timer - dt).max(0.0);
        }
        let is_boosting = boost_timer > 0.0;

        let target_max = if is_boosting { max_boost_kmh } else { max_base_kmh };
        let pitch_target: f32;
        if is_boosting {
            speed_kmh += (target_max - speed_kmh) * (1.0 - (-4.5 * dt).exp());
            pitch_target = 0.075;
        } else if accel > 0.5 {
            let accel_rate = 205.0 * (1.0 - 0.26 * (speed_kmh / max_base_kmh));
            speed_kmh = (speed_kmh + accel_rate * dt).min(target_max);
            pitch_target = 0.04;
        } else if brake > 0.5 {
            speed_kmh = (speed_kmh - 440.0 * dt).max(0.0);
            pitch_target = -0.07;
        } else {
            speed_kmh = (speed_kmh - 95.0 * dt).max(0.0);
            pitch_target = 0.0;
        }
        if !is_boosting && speed_kmh > max_base_kmh {
            speed_kmh -= 150.0 * dt;
        }

        // Pure Arcade Drift
        let wants_drift = drift_held != 0 && speed_kmh > 170.0;
        if wants_drift {
            is_drifting = true;
            if steer.abs() > 0.0 || lat_vel.abs() > 5.0 {
                drift_charge += dt;
                boost_meter = (boost_meter + 19.0 * dt).min(100.0);
            }
        } else {
            if is_drifting && drift_charge > 0.42 {
                boost_timer = boost_timer.max(0.95);
                boost_meter = (boost_meter + 14.0).min(100.0);
                events |= 8;
            }
            is_drifting = false;
            drift_charge = 0.0;
        }

        // Track curvature via Rust spline sampling
        let cur = sample_frame_internal(t);
        let ahead = sample_frame_internal(t + 12.0 / track_length);
        let turn_rate = (ahead[3] * cur[9] + ahead[4] * cur[10] + ahead[5] * cur[11]) / 12.0;

        let world_speed = speed_kmh * kmh_to_units;
        let max_lat = if is_drifting { 34.0 } else { 22.5 };
        let steer_accel = if is_drifting { 15.0 } else { 18.0 };
        let glide_decay = if is_drifting { 3.2 } else { 6.2 };

        if steer.abs() > 0.01 {
            let target_vel = steer * max_lat;
            lat_vel += (target_vel - lat_vel) * (1.0 - (-steer_accel * dt).exp());
        } else {
            lat_vel *= (-glide_decay * dt).exp();
        }

        let cent = -turn_rate * world_speed * world_speed * (if is_drifting { 0.28 } else { 0.44 });
        lat_vel = (lat_vel + cent * dt).clamp(-42.0, 42.0);
        lateral += lat_vel * dt;

        // Barrier collision vs open-edge drop-off
        let wall_sign = if lateral >= 0.0 { 1.0 } else { -1.0 };
        if has_barrier != 0 {
            if lateral.abs() >= margin {
                let impact_vel = if (lat_vel >= 0.0) == (wall_sign >= 0.0) {
                    lat_vel.abs()
                } else {
                    0.0
                };
                lateral = wall_sign * margin;
                if impact_vel > 3.5 {
                    let loss = (0.85 - impact_vel * 0.012).max(0.65);
                    speed_kmh = (speed_kmh * loss).max(95.0);
                    boost_timer *= 0.25;
                    lat_vel = -wall_sign * (impact_vel * 0.55).max(6.5);
                    wall_shake = (0.16 + impact_vel * 0.014).min(0.42);
                    events |= 1;
                } else {
                    lat_vel = -wall_sign * 1.4;
                    speed_kmh = (speed_kmh - 290.0 * dt).max(100.0);
                    wall_shake = wall_shake.max(0.08);
                    events |= 2;
                }
            }
        } else if lateral.abs() > half_width + 0.55 {
            is_drifting = false;
            events |= 4;
        }

        // Visual tilt
        let lat_norm = (lat_vel / max_lat).clamp(-1.0, 1.0);
        let t_roll = -steer * (if is_drifting { 0.42 } else { 0.30 }) - lat_norm * 0.16;
        let t_yaw = if is_drifting {
            -steer * 0.44 - lat_norm * 0.12
        } else {
            -steer * 0.16 - lat_norm * 0.08
        };
        v_roll += (t_roll - v_roll) * (1.0 - (-12.0 * dt).exp());
        v_pitch += (pitch_target - v_pitch) * (1.0 - (-9.0 * dt).exp());
        v_yaw += (t_yaw - v_yaw) * (1.0 - (-12.0 * dt).exp());

        // Advance spline t
        t = (t + (world_speed * dt) / track_length) % 1.0;
        if t < 0.0 {
            t += 1.0;
        }

        PLAYER_STATE[0] = t;
        PLAYER_STATE[1] = lateral;
        PLAYER_STATE[2] = lat_vel;
        PLAYER_STATE[3] = speed_kmh;
        PLAYER_STATE[4] = boost_meter;
        PLAYER_STATE[5] = boost_timer;
        PLAYER_STATE[6] = drift_charge;
        PLAYER_STATE[7] = if is_drifting { 1.0 } else { 0.0 };
        PLAYER_STATE[8] = wall_shake;
        PLAYER_STATE[9] = v_roll;
        PLAYER_STATE[10] = v_pitch;
        PLAYER_STATE[11] = v_yaw;
        PLAYER_STATE[12] = events as f32;
    }
}
