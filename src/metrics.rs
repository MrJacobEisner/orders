use lazy_static::lazy_static;
use prometheus::{IntCounter, IntCounterVec, Opts};

lazy_static! {
    pub static ref HTTP_REQUESTS: IntCounterVec = {
        let opts = Opts::new("orders_http_requests_total", "Total HTTP requests by method and path");
        let c = IntCounterVec::new(opts, &["method", "path"]).unwrap();
        prometheus::register(Box::new(c.clone())).ok();
        c
    };
    pub static ref ORDERS_CREATED: IntCounter = {
        let c = IntCounter::new("orders_created_total", "Orders successfully created").unwrap();
        prometheus::register(Box::new(c.clone())).ok();
        c
    };
}
