import { describe, expect, it } from "vitest";
import { apiTarget } from "../dev-proxy.mjs";

// `npm run dev` forwards /api to the Service at the port that Service reads, and to 8000 only when none is named
// (8000 may be the Service a person really uses, README "homeとport").
describe("the dev server's API target", () => {
  it("is 8000 when no port is named, and an empty value counts as not named", () => {
    expect(apiTarget({})).toBe("http://127.0.0.1:8000");
    expect(apiTarget({ QUANTSDIG_PORT: "", QRP_PORT: "" })).toBe("http://127.0.0.1:8000");
  });
  it("follows QUANTSDIG_PORT, or QRP_PORT its name before", () => {
    expect(apiTarget({ QUANTSDIG_PORT: "8101" })).toBe("http://127.0.0.1:8101");
    expect(apiTarget({ QRP_PORT: "8102" })).toBe("http://127.0.0.1:8102");
    expect(apiTarget({ QUANTSDIG_PORT: "8103", QRP_PORT: "8103" })).toBe("http://127.0.0.1:8103");
  });
  it("refuses two different ports and a value that is not a port, as the Service does", () => {
    expect(() => apiTarget({ QUANTSDIG_PORT: "8101", QRP_PORT: "8102" })).toThrow(/both set and differ/);
    for (const bad of ["abc", "0", "65536", "80.5", "-1"]) expect(() => apiTarget({ QUANTSDIG_PORT: bad })).toThrow(/not a port number/);
  });
});
