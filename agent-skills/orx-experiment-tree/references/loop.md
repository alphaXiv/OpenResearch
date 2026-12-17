# A better scorer that makes search worse

Suppose a researcher wants people to find papers from a rough description.
You train a larger model to reorder the top twenty search results. It scores
better on held-out pairs of papers, but fewer searches put the right paper
first. Repeating the training with another seed gives the same surprise.

Find earlier ranking experiments. Did they use the same candidate lists?
Compare the two models on identical lists, then read the queries where the
top result changed. Show the researcher a pair that made you reconsider the
approach. They may recognize a kind of query the training data misses.

Check how often the right paper was even among the twenty. No change to the
scorer can rescue an absent paper. If that explains most misses, improving
candidate retrieval may be the best next experiment. If the paper was there
and the larger model pushed it down, investigate the mismatch between training
pairs and real queries.

Record the finding on the larger model's node. Someone returning to it should
be able to tell why a better score led you to change direction and under what
conditions it might be worth trying again.
