-- a small shop to query and capture
CREATE TABLE customers (id int PRIMARY KEY, name text NOT NULL, city text);
CREATE TABLE orders (id int PRIMARY KEY, customer_id int REFERENCES customers, status text NOT NULL, total numeric(10,2), created_at timestamptz DEFAULT now());
INSERT INTO customers SELECT g, 'customer ' || g, (ARRAY['Kathmandu','Pokhara','Lalitpur'])[1 + g % 3] FROM generate_series(1, 200) g;
INSERT INTO orders SELECT g, 1 + g % 200, (ARRAY['paid','shipped','refunded'])[1 + g % 3], (g % 97) * 3.5, now() - g * interval '1 minute' FROM generate_series(1, 5000) g;
