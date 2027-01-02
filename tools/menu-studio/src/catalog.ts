// Studio fixtures are keyed by unique title, not the current sort position.
type Game = {
  plays: number;
  minutes: number;
  days: number;
  completed?: boolean;
  metadata?: {
    genre: string;
    rating: number;
    year: number;
    players: number;
    description: string;
  };
  // Index in the demo artwork sheet. Some games deliberately have no media.
  tile?: number;
};

const catalog: Record<string, Game> = {
  "Snow Rush": { plays: 7, minutes: 85, days: 4 },
  "Coral Reef": { plays: 3, minutes: 56, days: 1 },
  "Copper Knight": { plays: 0, minutes: 0, days: 0 },
  "Crater Run": { plays: 1, minutes: 7, days: 15 },
  "Jet Bay": { plays: 4, minutes: 93, days: 12 },
  "Pixel Patrol": { plays: 0, minutes: 0, days: 0 },
  "Prism Arena": { plays: 8, minutes: 121, days: 2 },
  "Solar Drift": { plays: 2, minutes: 34, days: 7 },
  "Space Orchard": { plays: 0, minutes: 0, days: 0 },
  "Turnip Cup": { plays: 2, minutes: 18, days: 3 },
  "Volt Runner": { plays: 0, minutes: 0, days: 0 },
  "Cloud Castle": {
    plays: 19,
    minutes: 204,
    days: 6,
    tile: 0,
    metadata: {
      genre: "Platformer",
      rating: 4.6,
      year: 1994,
      players: 2,
      description:
        "Climb a chain of floating islands to bring the runaway castle back to earth.",
    },
  },
  "Ember Coast": {
    plays: 0,
    minutes: 0,
    days: 0,
    tile: 1,
    metadata: {
      genre: "RPG",
      rating: 4.6,
      year: 2002,
      players: 1,
      description:
        "Sail between volcanic islands and find the last firekeeper before the tide turns.",
    },
  },
  "Harbor Lights": {
    plays: 8,
    minutes: 315,
    days: 1,
    completed: true,
    tile: 2,
    metadata: {
      genre: "Adventure",
      rating: 4.4,
      year: 1995,
      players: 1,
      description:
        "Keep the beacon lit and guide fishing boats through the midnight fog.",
    },
  },
  "Lemon Loop": {
    plays: 0,
    minutes: 0,
    days: 0,
    metadata: {
      genre: "Puzzle",
      rating: 4.7,
      year: 2018,
      players: 2,
      description:
        "Turn the tracks to link every lemon in a single unbroken loop.",
    },
  },
  "Mint Quest": {
    plays: 5,
    minutes: 221,
    days: 1,
    tile: 3,
    metadata: {
      genre: "RPG",
      rating: 4.8,
      year: 1992,
      players: 1,
      description:
        "Follow the river into the old forest in search of a cure for your village.",
    },
  },
  "Moon Garden": {
    plays: 0,
    minutes: 0,
    days: 0,
    tile: 4,
  },
  "Night Rally": {
    plays: 23,
    minutes: 143,
    days: 5,
    tile: 5,
    metadata: {
      genre: "Racing",
      rating: 4.2,
      year: 2003,
      players: 2,
      description:
        "Thread the midnight traffic and beat the clock on rain-slick city streets.",
    },
  },
  "Ocean Circuit": {
    plays: 0,
    minutes: 0,
    days: 0,
  },
  "Orbit Dash": {
    plays: 37,
    minutes: 98,
    days: 3,
    tile: 6,
    metadata: {
      genre: "Arcade",
      rating: 4.1,
      year: 2020,
      players: 1,
      description: "Slingshot between planets on your last tank of fuel.",
    },
  },
  "Paper Wings": {
    plays: 10,
    minutes: 182,
    days: 0,
    completed: true,
    tile: 7,
    metadata: {
      genre: "Arcade",
      rating: 4.8,
      year: 2001,
      players: 1,
      description:
        "Ride the updrafts and carry a paper plane across the mountains.",
    },
  },
  "Pocket Race": {
    plays: 0,
    minutes: 0,
    days: 0,
    metadata: {
      genre: "Racing",
      rating: 4.5,
      year: 1991,
      players: 2,
      description:
        "Build a tiny racer and challenge a friend on winding tabletop tracks.",
    },
  },
  Skybound: {
    plays: 14,
    minutes: 402,
    days: 2,
    completed: true,
  },
  "Star Circuit": {
    plays: 26,
    minutes: 152,
    days: 3,
    completed: true,
    tile: 8,
    metadata: {
      genre: "Racing",
      rating: 4.2,
      year: 1993,
      players: 2,
      description:
        "Chase the setting sun through a city of hairpin turns and rooftop shortcuts.",
    },
  },
  "Summit Trail": {
    plays: 12,
    minutes: 228,
    days: 0,
    tile: 10,
    metadata: {
      genre: "Adventure",
      rating: 4.7,
      year: 1995,
      players: 1,
      description:
        "Hike from the lakeshore to the lookout and trace a mysterious radio signal.",
    },
  },
  "Tiny Peak": {
    plays: 9,
    minutes: 113,
    days: 4,
    completed: true,
    tile: 9,
    metadata: {
      genre: "Platformer",
      rating: 4.3,
      year: 1990,
      players: 1,
      description:
        "Hop between snowy ledges and plant your flag above the clouds.",
    },
  },
  "Wild Skies": {
    plays: 18,
    minutes: 136,
    days: 1,
    completed: true,
    metadata: {
      genre: "Action",
      rating: 4.5,
      year: 2019,
      players: 2,
      description:
        "Fly in formation to defend a floating city from a swarm of mechanical birds.",
    },
  },
  "Wind Valley": {
    plays: 0,
    minutes: 0,
    days: 0,
    metadata: {
      genre: "Platformer",
      rating: 4.1,
      year: 1994,
      players: 1,
      description:
        "Catch a gust with your glider and explore the secret paths above the valley.",
    },
  },
};

export function stats(game: string): Game {
  return catalog[game];
}

export function lastPlayed(days: number) {
  return days === 0 ? "Today" : days === 1 ? "Yesterday" : `${days} days ago`;
}

export function playTime(minutes: number) {
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}
