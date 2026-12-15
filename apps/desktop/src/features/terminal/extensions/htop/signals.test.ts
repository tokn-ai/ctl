import { describe, expect, it } from "vitest";
import { htopCpu } from "./signals";

describe("htop CPU meters", () => {
  it("prefers a displayed overall reading and ignores memory, task and frequency figures", () => {
    expect(htopCpu(["  0[||| 30%]  1[    0%]", "Avg[|| 10.5% 2100MHz] Mem[||| 71%]"])).toBe(10.5);
    expect(htopCpu(["CPU[   0.0%]"])).toBe(0);
    expect(htopCpu(["CPU[||||100.0%]"])).toBe(100);
  });

  it("averages only online cores with valid values across rows and columns", () => {
    expect(htopCpu([
      "  0[|||     20,5%]  2[     offline]",
      "  1[||||||| 80.5%]  3[         101%]",
    ])).toBe(50.5);
    expect(htopCpu([" 0A[  10%]   0B[  20%]    CPU 1[ 0%]"])).toBe(10);
  });

  it("rejects unlabelled values, invalid percentages and incomplete bars", () => {
    expect(htopCpu(["PID USER CPU% MEM%", "3 task 42.0% 2%", "Mem[80%] Swp[2%]"])).toBeNull();
    expect(htopCpu(["CPU[1000%]  1[  -1%]  2[1.5GHz]", "Avg[10%"])).toBeNull();
  });
});
