-- Golden Master (ADR 0013 §5): the customers mart as recorded on the base
-- branch; any row that differs, either way, fails.
with actual as (
    select customer_id, first_order, most_recent_order, number_of_orders,
           cast(customer_lifetime_value as decimal(12, 2)) as customer_lifetime_value
    from {{ ref('customers') }}
),
golden as (
    select customer_id, cast(first_order as date) as first_order,
           cast(most_recent_order as date) as most_recent_order, number_of_orders,
           cast(customer_lifetime_value as decimal(12, 2)) as customer_lifetime_value
    from {{ ref('golden_customers') }}
)
(select * from actual except select * from golden)
union all
(select * from golden except select * from actual)
