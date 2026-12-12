-- Test queries for the demo-shop connection (database "demo" on amd1, read-only user).
-- Tables: customers 50k, products 2k, orders 500k, order_items 1.5M, page_views 1M.
-- The console shows at most 2,000 rows and stops any statement after 30 s.

-- ---------- light: milliseconds ----------

-- L1. one order by primary key
SELECT * FROM orders WHERE id = 123456;

-- L2. a customer's latest orders (index on customer_id)
SELECT id, status, placed_at, total FROM orders WHERE customer_id = 4242 ORDER BY placed_at DESC LIMIT 10;

-- L3. the items in one order, with product names
SELECT p.name, oi.quantity, oi.unit_price, oi.quantity * oi.unit_price AS line_total
FROM order_items oi JOIN products p ON p.id = oi.product_id
WHERE oi.order_id = 98765;

-- L4. products running low on stock
SELECT id, name, category, stock FROM products WHERE stock < 10 ORDER BY stock LIMIT 20;

-- L5. last hour of page views (index on at)
SELECT path, status, ms, at FROM page_views WHERE at > now() - interval '1 hour' ORDER BY at DESC LIMIT 50;

-- ---------- medium: under a second or so ----------

-- M1. orders per status
SELECT status, count(*) AS orders, round(sum(total), 2) AS revenue FROM orders GROUP BY status ORDER BY orders DESC;

-- M2. customers per country
SELECT country, count(*) FROM customers GROUP BY country ORDER BY count(*) DESC;

-- M3. slowest endpoints in the last 7 days
SELECT path, count(*) AS hits, percentile_cont(0.95) WITHIN GROUP (ORDER BY ms) AS p95_ms, max(ms) AS max_ms
FROM page_views WHERE at > now() - interval '7 days'
GROUP BY path ORDER BY p95_ms DESC;

-- ---------- heavy: seconds, full scans, big joins and sorts ----------

-- H1. monthly revenue over two years (scans all orders)
SELECT date_trunc('month', placed_at) AS month, count(*) AS orders, round(sum(total), 2) AS revenue
FROM orders WHERE status NOT IN ('cancelled', 'refunded')
GROUP BY 1 ORDER BY 1;

-- H2. revenue by category (joins 1.5M items to products)
SELECT p.category, sum(oi.quantity) AS units, round(sum(oi.quantity * oi.unit_price), 2) AS revenue
FROM order_items oi JOIN products p ON p.id = oi.product_id
GROUP BY p.category ORDER BY revenue DESC;

-- H3. top 20 customers by lifetime spend (orders x customers, big sort)
SELECT c.name, c.city, count(o.id) AS orders, round(sum(o.total), 2) AS spent
FROM orders o JOIN customers c ON c.id = o.customer_id
WHERE o.status <> 'cancelled'
GROUP BY c.id, c.name, c.city ORDER BY spent DESC LIMIT 20;

-- H4. best-selling products per category, with a window function
SELECT * FROM (
  SELECT p.category, p.name, sum(oi.quantity) AS units,
         rank() OVER (PARTITION BY p.category ORDER BY sum(oi.quantity) DESC) AS rnk
  FROM order_items oi JOIN products p ON p.id = oi.product_id
  GROUP BY p.category, p.name
) t WHERE rnk <= 3 ORDER BY category, rnk;

-- H5. three-way join: what each country buys (orders x items x products x customers)
SELECT c.country, p.category, round(sum(oi.quantity * oi.unit_price), 2) AS revenue
FROM order_items oi
JOIN orders o ON o.id = oi.order_id
JOIN customers c ON c.id = o.customer_id
JOIN products p ON p.id = oi.product_id
GROUP BY c.country, p.category ORDER BY c.country, revenue DESC;

-- H6. distinct visitors per day and error rate (count distinct over 1M rows)
SELECT date_trunc('day', at) AS day, count(DISTINCT customer_id) AS visitors,
       round(100.0 * count(*) FILTER (WHERE status >= 500) / count(*), 2) AS error_pct
FROM page_views GROUP BY 1 ORDER BY 1;

-- ---------- limits: these should fail cleanly ----------

-- X1. hits the 30 s statement timeout (cross join of 1M x 500k rows)
SELECT count(*) FROM page_views pv, orders o WHERE pv.ms + o.id = -1;

-- X2. refused: the connection is read-only
DELETE FROM orders WHERE id = 1;
