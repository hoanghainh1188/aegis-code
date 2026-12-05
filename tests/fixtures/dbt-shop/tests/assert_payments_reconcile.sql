-- Every cent paid lands on an order.
select 1
from (select sum(amount) as total from {{ ref('orders') }}) as o
cross join (select sum(amount) as total from {{ ref('stg_payments') }}) as p
where o.total <> p.total
