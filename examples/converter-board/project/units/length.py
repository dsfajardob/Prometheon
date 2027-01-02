"""Length: kilometres and miles, metres and feet."""

KM_PER_MI = 1.609344
M_PER_FT = 0.3048

CONVERSIONS = {
    ("km", "mi"): lambda km: km / KM_PER_MI,
    ("mi", "km"): lambda mi: mi * KM_PER_MI,
    ("m", "ft"): lambda m: m / M_PER_FT,
    ("ft", "m"): lambda ft: ft * M_PER_FT,
}
