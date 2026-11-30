/** Reports `typeof value["key"]`: a key probed on an untyped value, which reads as absent when it is misspelled. */
export default {
  meta: {
    type: "problem",
    messages: { probe: "define a TypeScript interface and a type guard instead of probing a key with typeof" },
  },
  create(context: any) {
    return {
      UnaryExpression(node: any) {
        const target = node.argument;
        if (node.operator === "typeof" && target.type === "MemberExpression" && target.computed && target.property.type === "Literal")
          context.report({ node: target, messageId: "probe" });
      },
    };
  },
};
