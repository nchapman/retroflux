import { Clock3, Star } from "lucide-react";
import { Cartridge } from "./Controls";
import { lastPlayed, playTime, stats } from "./catalog.ts";
import "./gamePreview.css";

export function GamePreview({ game }: { game: string }) {
  const { metadata, tile, minutes, plays, days } = stats(game);
  // One small sheet keeps every demo image ready during rapid navigation.
  const index = tile ?? 11;
  return (
    <section className="game-preview" aria-label="Selected game">
      <div className="game-art" aria-hidden="true">
        <div
          style={{
            backgroundPosition: `${((index % 4) * 100) / 3}% ${Math.floor(index / 4) * 50}%`,
          }}
        />
        {tile === undefined && <Cartridge />}
      </div>
      <div className="game-copy">
        <div className="game-heading">
          <h2>{game}</h2>
          {metadata && (
            <span aria-label={`Rating: ${metadata.rating} out of 5`}>
              <Star fill="currentColor" />
              {metadata.rating.toFixed(1)}
            </span>
          )}
        </div>
        {metadata && (
          <>
            <p className="game-facts">
              {metadata.year} · {metadata.genre} ·{" "}
              {metadata.players === 1
                ? "1 player"
                : `1–${metadata.players} players`}
            </p>
            <p className="game-story">{metadata.description}</p>
          </>
        )}
        <p className="game-history">
          <Clock3 />
          {plays
            ? `${playTime(minutes)} played · ${lastPlayed(days)}`
            : "Not yet played"}
        </p>
      </div>
    </section>
  );
}
