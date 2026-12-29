import { expect, it } from "vitest";
import { orderReasonLabel } from "./strategyLabels";

// 旧番号 1292 (信用の買い建て): the two sells a margin run adds have their own names.
it("names the sells a margin run adds", () => {
  expect(orderReasonLabel("EXIT_MARGIN_CALL")).toBe("追証で全数量売却（信用）");
  expect(orderReasonLabel("EXIT_MARGIN_TERM")).toBe("信用の期限で全数量売却");
});
