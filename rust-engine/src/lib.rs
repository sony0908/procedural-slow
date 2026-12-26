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

        // Smooth arcade acceleration & braking
        let target_max = if is_boosting { max_boost_kmh } else { max_base_kmh };
        let pitch_target: f32;
        if is_boosting {
            speed_kmh += (target_max - speed_kmh) * (1.0 - (-5.0 * dt).exp());
            pitch_target = 0.075;
        } else if accel > 0.5 {
            let accel_rate = 220.0 * (1.0 - 0.25 * (speed_kmh / max_base_kmh));
            speed_kmh = (speed_kmh + accel_rate * dt).min(target_max);
            pitch_target = 0.035;
        } else if brake > 0.5 {
            speed_kmh = (speed_kmh - 480.0 * dt).max(0.0);
            pitch_target = -0.07;
        } else {
            speed_kmh = (speed_kmh - 85.0 * dt).max(0.0);
            pitch_target = 0.0;
        }
        if !is_boosting && speed_kmh > max_base_kmh {
            speed_kmh -= 155.0 * dt;
        }

        // Responsive, balanced arcade steering (crisp enough for hairpins, smooth on light taps)
        let steer_resp = if steer.abs() > 0.01 { 8.2 } else { 7.5 };
        steer_smooth += (steer - steer_smooth) * (1.0 - (-steer_resp * dt).exp());
        // Mild progressive curve: clean micro-adjustments on taps, strong turn-in when held
        let steer_shaped = steer_smooth * (0.62 + 0.38 * steer_smooth.abs());

        // --- FLUID DRIFT-LOCK WITH 3-TIER TURBO ---
        let can_drift = drift_held != 0 && speed_kmh > 175.0;
        if can_drift {
            if drift_dir.abs() < 0.5 {
                if steer.abs() > 0.1 {
                    drift_dir = if steer > 0.0 { 1.0 } else { -1.0 };
                    events |= 128;
                } else if car_angle.abs() > 0.10 {
                    drift_dir = if car_angle > 0.0 { 1.0 } else { -1.0 };
                    events |= 128;
                }
            }
            if drift_dir.abs() > 0.5 {
                let into_drift = if (steer * drift_dir) > 0.1 { 1.35 } else { 0.85 };
                drift_charge += dt * into_drift;
                boost_meter = (boost_meter + 18.0 * dt).min(100.0);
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
        let is_drifting = drift_dir.abs() > 0.5;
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

        // Track curvature ahead: as road curves right (turn_rate > 0), car's relative heading naturally points left!
        let cur = sample_frame_internal(t);
        let ahead = sample_frame_internal(t + 12.0 / track_length);
        let turn_rate = (ahead[3] * cur[9] + ahead[4] * cur[10] + ahead[5] * cur[11]) / 12.0;

        let world_speed = speed_kmh * kmh_to_units;
        let speed_factor = (speed_kmh / 165.0).clamp(0.22, 1.0);

        // --- BALANCED ARCADE STEERING (RESPONSIVE CORNERING + SMOOTH CONTROL) ---
        let turn_authority = if is_drifting { 1.58 } else { 1.18 };
        let max_angle = if is_drifting { 0.56 } else { 0.42 };

        car_angle += steer_shaped * turn_authority * speed_factor * dt;

        // If drifting, maintain a smooth base drift carve that you can tighten or widen with steer
        if is_drifting {
            let drift_bias = drift_dir * 0.25;
            car_angle += (drift_bias - car_angle) * (1.0 - (-1.6 * dt).exp());
        } else if steer.abs() < 0.05 {
            // Smooth aerodynamic straightening (1.25/s) — never snaps to center of track!
            car_angle *= (-1.25 * dt).exp();
        }

        // Fair road curvature push (0.48) so corners feel exciting without flinging you off the edge
        car_angle -= turn_rate * world_speed * 0.48 * dt;
        car_angle = car_angle.clamp(-max_angle, max_angle);

        // True forward-vector projection onto track (lateral = sin(angle) * speed, forward = cos(angle) * speed)
        let mut lat_vel = car_angle.sin() * world_speed;
        let fwd_vel = car_angle.cos() * world_speed;

        // Anti-Gravity Magnetic Edge Cushion on open-edge sections:
        // Softly resists outward drift near the lip so you can recover instead of falling by accident!
        if has_barrier == 0 && lateral.abs() > half_width - 2.0 {
            let edge_sign = if lateral >= 0.0 { 1.0 } else { -1.0 };
            let moving_outward = (lat_vel >= 0.0) == (edge_sign >= 0.0);
            if moving_outward {
                // Soft magnetic drag slows outward slide near the edge
                lat_vel *= 0.58;
                car_angle -= edge_sign * 0.55 * dt;
            }
            // Extra recovery grip if player is actively steering back toward the track
            if (steer * edge_sign) < -0.1 {
                car_angle -= edge_sign * 0.65 * dt;
            }
        }

        lateral += lat_vel * dt;

        // Barrier collision vs forgiving open-edge drop-off (hover-wing overhang = +1.85 units)
        let wall_sign = if lateral >= 0.0 { 1.0 } else { -1.0 };
        if has_barrier != 0 {
            if lateral.abs() >= margin {
                let impact_vel = if (lat_vel >= 0.0) == (wall_sign >= 0.0) {
                    lat_vel.abs()
                } else {
                    0.0
                };
                lateral = wall_sign * margin;
                if impact_vel > 4.2 {
                    let loss = (0.84 - impact_vel * 0.011).max(0.64);
                    speed_kmh = (speed_kmh * loss).max(95.0);
                    boost_timer *= 0.2;
                    // Smooth deflection off the rail
                    car_angle = -wall_sign * (car_angle.abs() * 0.40).clamp(0.06, 0.16);
                    drift_dir = 0.0;
                    drift_charge = 0.0;
                    events |= 1;
                } else {
                    if (car_angle >= 0.0) == (wall_sign >= 0.0) {
                        car_angle *= 0.45;
                    }
                    speed_kmh = (speed_kmh - 240.0 * dt).max(100.0);
                    events |= 2;
                }
            }
        } else if lateral.abs() > half_width + 1.85 {
            drift_dir = 0.0;
            drift_charge = 0.0;
            events |= 4;
        }

        // Visual orientation matches the actual car_angle so nose points EXACTLY where you're driving!
        let extra_drift_yaw = if is_drifting { -drift_dir * 0.22 } else { 0.0 };
        let t_yaw = -car_angle * 1.15 + extra_drift_yaw;
        let t_roll = -steer_smooth * (if is_drifting { 0.30 } else { 0.22 }) - car_angle * 0.20;

        v_roll += (t_roll - v_roll) * (1.0 - (-9.5 * dt).exp());
        v_pitch += (pitch_target - v_pitch) * (1.0 - (-9.0 * dt).exp());
        v_yaw += (t_yaw - v_yaw) * (1.0 - (-11.0 * dt).exp());

        // Advance spline t along forward component
        t = (t + (fwd_vel * dt) / track_length) % 1.0;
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
    }
}
