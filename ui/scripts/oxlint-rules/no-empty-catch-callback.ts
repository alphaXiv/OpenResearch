/** Reports a rejection handler that does nothing: `.catch(() => {})` and `.then(onDone, () => {})`. */
const isFunction = (node: any) => node?.type === "ArrowFunctionExpression" || node?.type === "FunctionExpression";
const isEmptyHandler = (node: any) => isFunction(node) && node.body.type === "BlockStatement" && node.body.body.length === 0;

export default {
  meta: {
    type: "problem",
    messages: { empty: "nothing is lost silently: handle or report the error" },
  },
  create(context: any) {
    return {
      CallExpression(node: any) {
        const callee = node.callee;
        if (callee.type !== "MemberExpression" || callee.computed) return;
        const handler = callee.property.name === "catch" ? node.arguments[0]
          : callee.property.name === "then" ? node.arguments[1]
          : undefined;
        if (isEmptyHandler(handler)) context.report({ node: handler, messageId: "empty" });
      },
    };
  },
};
