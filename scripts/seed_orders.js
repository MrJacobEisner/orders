// Seed real order documents into MongoDB for GET/search verification.
// Usage: mongo --host host:port data scripts/seed_orders.js
//    or: mongosh mongodb://host:port/data scripts/seed_orders.js

const now = new Date();
const earlier = new Date(now.getTime() - 86400000);

const orders = [
  {
    _id: "seed-order-1",
    customerId: "load-test-customer",
    customer: {
      id: "load-test-customer",
      firstName: "Load",
      lastName: "Tester",
      username: "loadtester"
    },
    address: {
      id: "addr-1",
      number: "10",
      street: "Weave St",
      city: "London",
      postcode: "E1 6AN",
      country: "United Kingdom"
    },
    card: {
      id: "card-1",
      longNum: "4111111111111111",
      expires: "12/28",
      ccv: "123"
    },
    items: [
      { id: "item-1", itemId: "03fef6ac-1896-4ce8-bd69-b798f85c6e0b", quantity: 2, unitPrice: 17.15 }
    ],
    shipment: { id: "ship-seed-1", name: "load-test-customer" },
    date: earlier,
    total: 39.29
  },
  {
    _id: "seed-order-2",
    customerId: "load-test-customer",
    customer: {
      id: "load-test-customer",
      firstName: "Load",
      lastName: "Tester",
      username: "loadtester"
    },
    address: {
      id: "addr-1",
      number: "10",
      street: "Weave St",
      city: "London",
      postcode: "E1 6AN",
      country: "United Kingdom"
    },
    card: {
      id: "card-1",
      longNum: "4111111111111111",
      expires: "12/28",
      ccv: "123"
    },
    items: [
      { id: "item-2", itemId: "d3588630-ad8e-49df-bbd7-3167f7efb246", quantity: 1, unitPrice: 15.0 }
    ],
    shipment: { id: "ship-seed-2", name: "load-test-customer" },
    date: now,
    total: 19.99
  },
  {
    _id: "seed-order-other",
    customerId: "other-customer",
    customer: {
      id: "other-customer",
      firstName: "Other",
      lastName: "User",
      username: "other"
    },
    address: {
      id: "addr-2",
      number: "1",
      street: "Other Rd",
      city: "Paris",
      postcode: "75001",
      country: "France"
    },
    card: {
      id: "card-2",
      longNum: "5555555555554444",
      expires: "01/27",
      ccv: "999"
    },
    items: [
      { id: "item-3", itemId: "a0a4f044-b040-410d-8ead-4de0446aec7e", quantity: 3, unitPrice: 10.0 }
    ],
    shipment: { id: "ship-seed-3", name: "other-customer" },
    date: now,
    total: 34.99
  }
];

const coll = db.getCollection("customerOrder");
orders.forEach(function (o) {
  coll.replaceOne({ _id: o._id }, o, { upsert: true });
});
print("Seeded " + orders.length + " orders into customerOrder");
