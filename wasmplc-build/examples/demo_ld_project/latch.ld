{
  "kind": "ld",
  "version": 0,
  "pou": "Latch",
  "pouType": "program",
  "declarations": "VAR\n    start AT %IX0.0 : BOOL;\n    halt AT %IX0.1 : BOOL;\n    jog AT %IX0.2 : BOOL;\n    motor AT %QX0.0 : BOOL;\n    pulsed AT %QX0.1 : BOOL;\nEND_VAR",
  "nodes": [
    {
      "id": "r1",
      "kind": "rail",
      "x": 0,
      "y": 0
    },
    {
      "id": "c1",
      "kind": "contact",
      "x": 1,
      "y": 0,
      "variable": "start",
      "modifier": "none",
      "sources": [
        {
          "node": "r1"
        }
      ]
    },
    {
      "id": "c2",
      "kind": "contact",
      "x": 1,
      "y": 2,
      "variable": "motor",
      "modifier": "none",
      "sources": [
        {
          "node": "r1"
        }
      ]
    },
    {
      "id": "c3",
      "kind": "contact",
      "x": 3,
      "y": 0,
      "variable": "halt",
      "modifier": "negated",
      "sources": [
        {
          "node": "c1"
        },
        {
          "node": "c2"
        }
      ]
    },
    {
      "id": "q1",
      "kind": "coil",
      "x": 6,
      "y": 0,
      "variable": "motor",
      "modifier": "none",
      "sources": [
        {
          "node": "c3"
        }
      ]
    },
    {
      "id": "r2",
      "kind": "rail",
      "x": 0,
      "y": 5
    },
    {
      "id": "c4",
      "kind": "contact",
      "x": 1,
      "y": 5,
      "variable": "jog",
      "modifier": "rising",
      "sources": [
        {
          "node": "r2"
        }
      ]
    },
    {
      "id": "q2",
      "kind": "coil",
      "x": 6,
      "y": 5,
      "variable": "pulsed",
      "modifier": "none",
      "sources": [
        {
          "node": "c4"
        }
      ]
    }
  ]
}
