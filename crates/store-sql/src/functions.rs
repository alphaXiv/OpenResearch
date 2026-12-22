use diesel::expression::functions::declare_sql_function;
use diesel::sql_types::*;

#[declare_sql_function]
extern "SQL" {
    #[sql_name = "coalesce"]
    fn coalesce<ST: SingleValue>(value: Nullable<ST>, fallback: ST) -> ST;

    #[sql_name = "coalesce"]
    fn coalesce_nullable<ST: SingleValue>(
        value: Nullable<ST>,
        fallback: Nullable<ST>,
    ) -> Nullable<ST>;

    fn length(value: Jsonb) -> BigInt;

    fn substr(text: Text, start: Integer, length: Integer) -> Text;

    #[aggregate]
    #[sql_name = "SUM"]
    fn sum_bigint(value: Nullable<BigInt>) -> Nullable<BigInt>;

    fn nullif<ST: SingleValue>(value: ST, other: ST) -> Nullable<ST>;

    #[sql_name = "nullif"]
    fn nullif_nullable<ST: SingleValue>(value: Nullable<ST>, other: Nullable<ST>) -> Nullable<ST>;

    #[sql_name = "min"]
    fn least<ST: SingleValue>(left: ST, right: ST) -> ST;

    #[sql_name = "max"]
    fn greatest<ST: SingleValue>(left: ST, right: ST) -> ST;

    #[sql_name = "substr"]
    fn substr_from(text: Text, start: Integer) -> Text;

    fn glob(pattern: Text, text: Text) -> Bool;

    fn instr<ST: SingleValue>(text: ST, needle: Text) -> Integer;

    fn trim(text: Nullable<Text>) -> Nullable<Text>;

    #[sql_name = "date"]
    fn date_with<ST: SingleValue>(time: ST, unit: Text, zone: Text) -> Nullable<Text>;

    #[sql_name = "date"]
    fn date_shifted(time: BigInt, unit: Text, zone: Text, shift: Text) -> Nullable<Text>;

    fn strftime(format: Text, time: Nullable<Text>, zone: Text) -> Nullable<Text>;
}
