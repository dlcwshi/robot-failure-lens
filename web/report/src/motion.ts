// SPDX-License-Identifier: MPL-2.0

// Illustration coordinates only. Never convert them to report samples or evidence.
namespace Motion {
  export type Scenario = "transfer" | "drop" | "approach";
  export const fps = 20;
  export const release = 4.35;
  export const lastFrame = (mode: Scenario) => mode === "approach" ? 32 : 160;

  export function pose(mode: Scenario, frame: number) {
    const time = Math.min(lastFrame(mode), Math.max(0, frame)) / fps;
    const ease = (from: number, to: number) => {
      const phase = Math.max(0, Math.min(1, (time - from) / (to - from)));
      return (1 - Math.cos(Math.PI * phase)) / 2;
    };
    const height = 65 * (1 - ease(0, 1.6) + ease(2, 3) - ease(6, 7) + ease(7.3, 8));
    const x = 250 + 164 * ease(3, 6);
    const y = 153 - height;
    const dropping = mode === "drop" && time >= release;
    const gap = 10 + 10 * (1 - ease(1.6, 2) + (mode === "drop" ? ease(release, release + 0.12) : ease(7, 7.3)));
    let cubeX = x;
    let cubeY = Math.min(161, y + 8);
    if (time <= 2) cubeY = 161;
    if (dropping) {
      // Continue at the tool's release velocity until the block meets the bench.
      const angle = Math.PI * (release - 3) / 3;
      const flight = Math.min(time - release, Math.sqrt(65 / 980));
      cubeX = 250 + 82 * (1 - Math.cos(angle)) + 82 * Math.sin(angle) * Math.PI / 3 * flight;
      cubeY = 96 + 980 * flight * flight;
    } else if (time >= 7) cubeY = 161;

    const dx = x - 145, dy = y - 25 - 139;
    const distance = Math.hypot(dx, dy);
    const angle = Math.atan2(dy, dx) - Math.acos((distance ** 2 + 138 ** 2 - 160 ** 2) / (276 * distance));
    const elbowX = 145 + 138 * Math.cos(angle), elbowY = 139 + 138 * Math.sin(angle);
    const wrist = Math.atan2(y - 25 - elbowY, x - elbowX);
    return { x, y, gap, height, cubeX, cubeY, elbowX, elbowY, upper:angle * 180 / Math.PI, forearm:wrist * 180 / Math.PI };
  }
}
