use crate::constants::NUM_COLORS;
use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};
use std::fmt::Display;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Color {
    #[serde(rename = "R")]
    Red,
    #[serde(rename = "Y")]
    Yellow,
    #[serde(rename = "G")]
    Green,
    #[serde(rename = "B")]
    Blue,
    #[serde(rename = "P")]
    Purple,
}
impl Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let color = match self {
            Color::Red => "R",
            Color::Yellow => "Y",
            Color::Green => "G",
            Color::Blue => "B",
            Color::Purple => "P",
        };
        write!(f, "{}", color)
    }
}
impl FromStr for Color {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "R" => Ok(Color::Red),
            "Y" => Ok(Color::Yellow),
            "G" => Ok(Color::Green),
            "B" => Ok(Color::Blue),
            "P" => Ok(Color::Purple),
            _ => Err(format!("Invalid color string: {}", s)),
        }
    }
}
pub const ALL_COLORS: [Color; NUM_COLORS] = [
    Color::Red,
    Color::Yellow,
    Color::Green,
    Color::Blue,
    Color::Purple,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dice {
    pub color: Color,
    pub face: u8,
}
impl Display for Dice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.color, self.face)
    }
}
impl Serialize for Dice {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let color_byte = match self.color {
            Color::Red => b'R',
            Color::Yellow => b'Y',
            Color::Green => b'G',
            Color::Blue => b'B',
            Color::Purple => b'P',
        };
        if self.face <= 9 {
            let buf = [color_byte, b'0' + self.face];
            let s = std::str::from_utf8(&buf).unwrap();
            serializer.serialize_str(s)
        } else {
            let s = format!("{}{}", self.color, self.face);
            serializer.serialize_str(&s)
        }
    }
}
impl<'de> Deserialize<'de> for Dice {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct DiceVisitor;
        impl serde::de::Visitor<'_> for DiceVisitor {
            type Value = Dice;

            fn expecting(
                &self,
                formatter: &mut std::fmt::Formatter,
            ) -> std::fmt::Result {
                formatter.write_str("a 2-character dice string like \"B5\"")
            }

            fn visit_str<E>(self, s: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                let [color_byte, face_byte] = *s.as_bytes() else {
                    return Err(E::custom(format!("Invalid dice format: {s}")));
                };
                let color = match color_byte {
                    b'R' => Color::Red,
                    b'Y' => Color::Yellow,
                    b'G' => Color::Green,
                    b'B' => Color::Blue,
                    b'P' => Color::Purple,
                    _ => return Err(E::custom(format!("Invalid color: {s}"))),
                };
                let face = match face_byte {
                    b'0'..=b'6' => face_byte - b'0',
                    _ => return Err(E::custom(format!("Invalid face: {s}"))),
                };
                Ok(Dice { color, face })
            }
        }
        deserializer.deserialize_str(DiceVisitor)
    }
}
impl Dice {
    pub fn roll(color: Color, rng: &mut impl Rng) -> Self {
        let face = rng.random_range(1..=6);
        Self { color, face }
    }
    pub fn reroll(&mut self, rng: &mut impl Rng) {
        self.face = rng.random_range(1..=6);
    }
    pub fn flip(&mut self) {
        if (1..=6).contains(&self.face) {
            self.face = 7 - self.face;
        }
    }
    pub fn increment(&mut self) {
        if self.face < 6 {
            self.face += 1;
        }
    }
    pub fn decrement(&mut self) {
        if self.face > 1 {
            self.face -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dice_serialization() {
        let die = Dice {
            color: Color::Blue,
            face: 5,
        };
        let serialized = serde_json::to_string(&die).unwrap();
        assert_eq!(serialized, r#""B5""#);
        let deserialized: Dice = serde_json::from_str(&serialized).unwrap();
        assert_eq!(deserialized, die);

        // Deserializing from owned serde_json::Value and wildcard face 0.
        let wild: Dice =
            serde_json::from_value(serde_json::json!("R0")).unwrap();
        assert_eq!(
            wild,
            Dice {
                color: Color::Red,
                face: 0
            }
        );

        // Multi-byte UTF-8 with byte len == 2 must return Err, not panic.
        assert!(serde_json::from_str::<Dice>(r#""é""#).is_err());
        assert!(serde_json::from_str::<Dice>(r#""B7""#).is_err());
        assert!(serde_json::from_str::<Dice>(r#""X3""#).is_err());
        assert!(serde_json::from_str::<Dice>(r#""B12""#).is_err());
    }

    #[test]
    fn test_dice_mutations() {
        let mut die = Dice {
            color: Color::Red,
            face: 2,
        };
        die.flip();
        assert_eq!(die.face, 5);
        die.increment();
        assert_eq!(die.face, 6);
        die.increment();
        assert_eq!(die.face, 6);
        die.face = 1;
        die.decrement();
        assert_eq!(die.face, 1);

        // Wildcard face 0 must not flip to 7.
        let mut wild = Dice {
            color: Color::Green,
            face: 0,
        };
        wild.flip();
        assert_eq!(wild.face, 0);
    }
}
